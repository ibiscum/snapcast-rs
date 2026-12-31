#!/usr/bin/env perl
use strict;
use warnings;
use Getopt::Long qw(GetOptions);
use Time::HiRes qw(sleep);

my $ssid = '';
my $ifname = 'wlan0';
my $band = '';
my $list = 0;
my $dry_run = 0;
my $help = 0;

GetOptions(
    'ssid=s'   => \$ssid,
    'ifname=s' => \$ifname,
    'band=s'   => \$band,
    'list'     => \$list,
    'dry-run'  => \$dry_run,
    'help|h'   => \$help,
) or die usage();

if ($help) {
    print usage();
    exit 0;
}

die "--band is required\n" . usage() if $band eq '';

if ($ssid eq '') {
    $ssid = current_ssid($ifname);
    die "Could not detect current SSID on interface '$ifname'. Pass --ssid explicitly.\n"
        if $ssid eq '';
}

my $band_key = normalize_band($band);
my ($min_freq, $max_freq) = band_range_mhz($band_key);
my @candidates = scan_candidates($ifname, $ssid, $min_freq, $max_freq, $list);

die "No access points found for SSID '$ssid' in band '$band_key' on interface '$ifname'.\n"
    unless @candidates;

@candidates = sort { $b->{signal} <=> $a->{signal} } @candidates;
my $best = $candidates[0];

if ($list) {
    print "Matching access points for SSID '$ssid' in band '$band_key' on '$ifname':\n";
    for my $ap (@candidates) {
        print "  BSSID=$ap->{bssid} FREQ=$ap->{freq}MHz SIGNAL=$ap->{signal}\n";
    }
    exit 0;
}

print "Selected BSSID=$best->{bssid} FREQ=$best->{freq}MHz SIGNAL=$best->{signal}\n";
my $network_id = network_id_for_ssid($ifname, $ssid);
die "No configured wpa_supplicant network found for SSID '$ssid' on '$ifname'.\n"
    if !defined $network_id;

my @cmd_set_bssid = ('wpa_cli', '-i', $ifname, 'bssid', $network_id, $best->{bssid});
my @cmd_select = ('wpa_cli', '-i', $ifname, 'select_network', $network_id);
my @cmd_reassoc = ('wpa_cli', '-i', $ifname, 'reassociate');

if ($dry_run) {
    print "Dry-run command: " . shell_join(@cmd_set_bssid) . "\n";
    print "Dry-run command: " . shell_join(@cmd_select) . "\n";
    print "Dry-run command: " . shell_join(@cmd_reassoc) . "\n";
    exit 0;
}

run_wpa_cli(@cmd_set_bssid);
run_wpa_cli(@cmd_select);
run_wpa_cli(@cmd_reassoc);

print "Requested switch for '$ssid' to $band_key GHz via $best->{bssid}.\n";
print "Verify with: iw dev $ifname link\n";

sub normalize_band {
    my ($raw) = @_;
    my $value = lc $raw;
    $value =~ s/\s+//g;
    return '2.4' if $value eq '2' || $value eq '2.4' || $value eq '2,4' || $value eq '2.4ghz' || $value eq '2,4ghz' || $value eq '2g';
    return '5' if $value eq '5' || $value eq '5ghz' || $value eq '5g';
    die "Unsupported --band value '$raw'. Use 2.4 or 5.\n";
}

sub band_range_mhz {
    my ($normalized_band) = @_;
    return (2400, 2500) if $normalized_band eq '2.4';
    return (4900, 5900) if $normalized_band eq '5';
    die "Unsupported normalized band '$normalized_band'.\n";
}

sub scan_candidates {
    my ($iface, $target_ssid, $min_freq, $max_freq, $list_mode) = @_;
    my ($scan_ok, $scan_msg) = try_trigger_scan($iface);
    if ($scan_ok) {
        sleep 2.0;
    } elsif (!$list_mode) {
        die "Failed to trigger Wi-Fi scan on '$iface'. Output:\n$scan_msg\n";
    } else {
        warn "Scan trigger failed on '$iface'; using cached results for --list.\n";
    }

    my @lines = capture_lines('wpa_cli', '-i', $iface, 'scan_results');

    my @rows;
    for my $line (@lines) {
        next if $line =~ /^bssid\s+\/\s+frequency\s+\/\s+signal level/i;
        my @parts = split /\t/, $line, 5;
        next if @parts < 5;
        my ($bssid, $freq, $signal, undef, $ssid) = @parts;
        next if $ssid ne $target_ssid;
        next if $freq !~ /^\d+$/;
        next if $signal !~ /^-?\d+$/;
        next if $freq < $min_freq || $freq > $max_freq;

        push @rows, {
            bssid  => $bssid,
            freq   => int($freq),
            signal => int($signal),
        };
    }

    if (!$scan_ok && !@rows && $list_mode) {
        my $current = current_link_candidate($iface, $target_ssid, $min_freq, $max_freq);
        push @rows, $current if defined $current;
    }

    return @rows;
}

sub try_trigger_scan {
    my ($iface) = @_;
    my @lines = capture_lines('wpa_cli', '-i', $iface, 'scan');
    my $joined = join "\n", @lines;
    return (0, $joined) if $joined =~ /^(FAIL|UNKNOWN COMMAND|Could not connect)/m;
    return (1, $joined);
}

sub current_ssid {
    my ($iface) = @_;
    my @status = capture_lines('wpa_cli', '-i', $iface, 'status');
    for my $line (@status) {
        if ($line =~ /^ssid=(.*)$/) {
            my $value = $1;
            return $value if $value ne '';
        }
    }
    return '';
}

sub network_id_for_ssid {
    my ($iface, $target_ssid) = @_;
    my @lines = capture_lines('wpa_cli', '-i', $iface, 'list_networks');
    my ($first_id, $current_id);
    for my $line (@lines) {
        next if $line =~ /^network id\s+/i;
        my @parts = split /\t/, $line, 4;
        next if @parts < 4;
        my ($id, $ssid, undef, $flags) = @parts;
        next if $ssid ne $target_ssid;
        $first_id = $id if !defined $first_id;
        $current_id = $id if $flags =~ /\[CURRENT\]/;
    }
    return defined $current_id ? $current_id : $first_id;
}

sub current_link_candidate {
    my ($iface, $target_ssid, $min_freq, $max_freq) = @_;
    my @lines;
    eval {
        @lines = capture_lines('iw', 'dev', $iface, 'link');
        1;
    } or return undef;

    return undef if grep { $_ =~ /^Not connected\./ } @lines;

    my ($ssid, $freq, $signal);
    for my $line (@lines) {
        if ($line =~ /^\s*SSID:\s*(.*)$/) {
            $ssid = $1;
        } elsif ($line =~ /^\s*freq:\s*(\d+)/) {
            $freq = int($1);
        } elsif ($line =~ /^\s*signal:\s*(-?\d+(?:\.\d+)?)\s*dBm/) {
            $signal = int($1);
        }
    }

    return undef if !defined $ssid || $ssid ne $target_ssid;
    return undef if !defined $freq || $freq < $min_freq || $freq > $max_freq;
    return undef if !defined $signal;

    return {
        bssid  => '(current-link)',
        freq   => $freq,
        signal => $signal,
    };
}

sub run_wpa_cli {
    my (@cmd) = @_;
    my @lines = capture_lines(@cmd);
    my $joined = join "\n", @lines;
    die "Command failed: " . shell_join(@cmd) . "\nOutput:\n$joined\n"
        if $joined =~ /^(FAIL|UNKNOWN COMMAND|Could not connect)/m;
}

sub capture_lines {
    my (@cmd) = @_;
    open my $fh, '-|', @cmd or die "Failed to run command: " . shell_join(@cmd) . " ($!)\n";
    my @lines;
    while (my $line = <$fh>) {
        chomp $line;
        push @lines, $line;
    }
    close $fh or die "Command failed: " . shell_join(@cmd) . "\n";
    return @lines;
}

sub shell_join {
    my @parts = @_;
    @parts = map {
        my $v = $_;
        $v =~ s/'/'"'"'/g;
        "'$v'";
    } @parts;
    return join(' ', @parts);
}

sub usage {
    return <<"USAGE";
Usage:
  perl scripts/wifi-band-switch.pl --band <2.4|5> [--ssid <name>] [--ifname wlan0] [--list] [--dry-run]

Examples:
  perl scripts/wifi-band-switch.pl --band 5 --ifname wlan0
  perl scripts/wifi-band-switch.pl --ssid MyNetwork --band 5 --ifname wlan0
  perl scripts/wifi-band-switch.pl --ssid MyNetwork --band 2.4 --list

Notes:
  - Uses wpa_supplicant control via wpa_cli (works with ifupdown/systemd setups).
  - If --ssid is omitted, the current SSID from wpa_cli status is used.
  - Selects the strongest AP in the requested band for the target SSID.
  - In --list mode, if scan triggering is denied, falls back to cached wpa_cli
    results and (if needed) current-link data from iw.
USAGE
}
