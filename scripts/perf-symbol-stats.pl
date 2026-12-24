#!/usr/bin/env perl
use strict;
use warnings;
use Getopt::Long qw(GetOptions);

my @patterns;
my $help = 0;
GetOptions(
    'symbol=s@' => \@patterns,
    'help|h'    => \$help,
) or die usage();

if ($help) {
    print usage();
    exit 0;
}

my @files = @ARGV;
die usage() unless @files;

@patterns = (
    'memcpy',
    'ioctl',
    'snapclient_rs::player::run_output',
    'FlacDecoder.*::decode',
) unless @patterns;

my @compiled = map { qr/$_/ } @patterns;
my %values_by_pattern;

for my $pattern (@patterns) {
    $values_by_pattern{$pattern} = [];
}

for my $file (@files) {
    my $fh;
    open $fh, '-|', 'perf', 'report', '-i', $file, '--stdio', '--no-children', '--sort', 'comm,dso,symbol'
        or die "failed to run perf report for '$file': $!";

    my %sum_for_file = map { $_ => 0.0 } @patterns;
    while (my $line = <$fh>) {
        chomp $line;
        next unless $line =~ /^\s*([0-9]+(?:\.[0-9]+)?)%\s+\S+\s+\S+\s+\[[^]]+\]\s+(.*\S)\s*$/;
        my ($pct, $symbol) = ($1 + 0.0, $2);
        for my $i (0 .. $#patterns) {
            if ($symbol =~ $compiled[$i]) {
                $sum_for_file{$patterns[$i]} += $pct;
            }
        }
    }

    close $fh or die "perf report failed for '$file'";
    for my $pattern (@patterns) {
        push @{ $values_by_pattern{$pattern} }, $sum_for_file{$pattern};
    }
}

print "Files:\n";
for my $file (@files) {
    print "  - $file\n";
}
print "\n";

printf "%-42s %8s %8s %8s %8s\n", "symbol-regex", "mean%", "median%", "min%", "max%";
printf "%-42s %8s %8s %8s %8s\n", "-" x 42, "-" x 8, "-" x 8, "-" x 8, "-" x 8;

for my $pattern (@patterns) {
    my @vals = @{ $values_by_pattern{$pattern} };
    my $mean = mean(@vals);
    my $median = median(@vals);
    my ($min, $max) = minmax(@vals);
    printf "%-42s %8.3f %8.3f %8.3f %8.3f\n", $pattern, $mean, $median, $min, $max;
}

print "\nPer-file sums (percent):\n";
print "pattern";
for my $file (@files) {
    print "\t$file";
}
print "\n";
for my $pattern (@patterns) {
    print $pattern;
    for my $v (@{ $values_by_pattern{$pattern} }) {
        printf "\t%.3f", $v;
    }
    print "\n";
}

sub mean {
    my @vals = @_;
    return 0 if !@vals;
    my $sum = 0;
    $sum += $_ for @vals;
    return $sum / @vals;
}

sub median {
    my @vals = sort { $a <=> $b } @_;
    return 0 if !@vals;
    my $n = @vals;
    return $vals[int($n / 2)] if $n % 2 == 1;
    return ($vals[$n / 2 - 1] + $vals[$n / 2]) / 2;
}

sub minmax {
    my @vals = @_;
    return (0, 0) if !@vals;
    my ($min, $max) = ($vals[0], $vals[0]);
    for my $v (@vals) {
        $min = $v if $v < $min;
        $max = $v if $v > $max;
    }
    return ($min, $max);
}

sub usage {
    return <<"USAGE";
Usage:
  perl scripts/perf-symbol-stats.pl [--symbol REGEX ...] perf-profiling-1.data perf-profiling-2.data ...

Defaults when --symbol is omitted:
  memcpy
  ioctl
  snapclient_rs::player::run_output
  FlacDecoder.*::decode

Example:
  perl scripts/perf-symbol-stats.pl \\
    --symbol 'memcpy' \\
    --symbol 'ioctl' \\
    --symbol 'snapclient_rs::player::run_output' \\
    --symbol 'FlacDecoder.*::decode' \\
    perf-profiling-{1..5}.data
USAGE
}
