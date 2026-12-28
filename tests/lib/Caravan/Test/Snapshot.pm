package Caravan::Test::Snapshot;
# Minimal, independent reader for cpanfile.snapshot (Carton format 1.0), used by the
# tests in place of Carton::Snapshot. It is strict on purpose: anything it can't parse is
# a test failure, because carton and carmel must be able to read what caravan writes.
use strict;
use warnings;

sub load {
    my($class, $path) = @_;
    my $self = bless { path => "$path", dists => [] }, $class;
    open my $fh, "<", $path or die "Can't open $path: $!";
    my $header = <$fh>;
    $header =~ /^# carton snapshot format: version 1\.0$/
      or die "$path: not a carton snapshot (header: $header)";
    my $line = <$fh>;
    $line =~ /^DISTRIBUTIONS$/ or die "$path: expected DISTRIBUTIONS, got $line";

    my($dist, $section);
    while (my $l = <$fh>) {
        chomp $l;
        if ($l =~ /^  (\S+)$/) {
            $dist = Caravan::Test::Snapshot::Dist->new(name => $1);
            push @{$self->{dists}}, $dist;
            undef $section;
        } elsif ($l =~ /^    (pathname): (.*)$/) {
            $dist->{pathname} = $2;
        } elsif ($l =~ /^    (provides|requirements):$/) {
            $section = $1;
        } elsif ($l =~ /^      (\S+) (.*)$/ && $section) {
            $dist->{$section}{$1} = $2;
        } elsif ($l =~ /^\s*$/) {
            next;
        } else {
            die "$path: can't parse line $.: '$l'";
        }
    }
    $self;
}

sub distributions { @{$_[0]{dists}} }

sub find {
    my($self, $module) = @_;
    for my $dist ($self->distributions) {
        return $dist if exists $dist->{provides}{$module};
    }
    return;
}

package Caravan::Test::Snapshot::Dist;
sub new { my($class, %args) = @_; bless { provides => {}, requirements => {}, %args }, $class }
sub name { $_[0]{name} }
sub pathname { $_[0]{pathname} }
sub provides { $_[0]{provides} }
sub requirements { $_[0]{requirements} }
sub version_for { $_[0]{provides}{$_[1]} }

1;
