package Caravan::Test::LibDir;
# What a `caravan lib install -L DIR` left in DIR, and the fixtures the tests migrated from
# cpanminus build from: its testdist/ directory, and a package index of real CPAN releases.
#
#   my $lib = $app->dir->child("lib");
#   installed($lib)->{"Try-Tiny-0.12"}          # that dist's install.json, or undef
#   installed_version($lib, "Try-Tiny")         # the version of Try-Tiny installed, or undef
#   module_file($lib, "Try::Tiny")              # its .pm in DIR, or undef
#   held_inode($file)                           # its inode, kept from reuse (see below)
#   testdist($app, "SelfDep")                   # a copy of testdist/SelfDep: "./SelfDep"
#   testdist_tarball($app, "HelloWorld-0.01")   # "./HelloWorld-0.01.tar.gz"
#   cpan_index($app, "repo", "Hash::MultiValue 0.02 M/MI/MIYAGAWA/Hash-MultiValue-0.02.tar.gz")
#                                               # "./repo": an index with those archives
use strict;
use warnings;
use base qw(Exporter);
use Config;
use JSON::PP ();
use Path::Tiny ();
use Caravan::Test ();
our @EXPORT = qw(installed installed_version module_file held_inode testdist testdist_tarball cpan_index);

our $TESTDIST = Path::Tiny->new("$Caravan::Test::TESTS/cpanm/testdist");

# dist name and version => install.json, for each dist in the lib
sub installed {
    my $lib = Path::Tiny->new(shift);
    my %out;
    for my $f (glob "$lib/lib/perl5/*/.meta/*/install.json") {
        my $j = JSON::PP->new->decode(Path::Tiny->new($f)->slurp_raw);
        $out{ $j->{dist} } = $j;
    }
    \%out;
}

sub installed_version {
    my ($lib, $name) = @_;
    my ($j) = grep { $_->{dist} eq "$name-$_->{version}" } values %{ installed($lib) };
    $j && $j->{version};
}

sub module_file {
    my ($lib, $module) = @_;
    (my $rel = "$module.pm") =~ s{::}{/}g;
    for my $d ("$lib/lib/perl5/$Config{archname}", "$lib/lib/perl5") {
        return "$d/$rel" if -f "$d/$rel";
    }
    undef;
}

# FILE's inode number, with FILE held open for the rest of the test. A test tells a file
# installed again from one left alone by its inode; holding the old file open keeps its
# inode allocated after it's replaced, so the new file can't get the same number (ext4
# hands a freed inode straight back out).
our @HELD;
sub held_inode {
    my $file = shift;
    open my $fh, '<', $file or die "open $file: $!";
    push @HELD, $fh;
    (stat $fh)[1];
}

# a copy of testdist/NAME in the test's dir: a build writes into a directory target
sub testdist {
    my ($app, $name) = @_;
    my $to = $app->dir->child($name);
    system("cp", "-R", $TESTDIST->child($name)->stringify, $to->stringify) == 0 or die "cp $name";
    "./$name";
}

sub testdist_tarball {
    my ($app, $name) = @_;
    system("tar", "-czf", $app->dir->child("$name.tar.gz")->stringify, "-C", $TESTDIST->stringify, $name) == 0 or die "tar $name";
    "./$name.tar.gz";
}

# An index at DIR in the test's dir listing "Module version AUTHOR-path" lines, with each
# archive fetched from CPAN (BackPAN included) once a test run
sub cpan_index {
    my ($app, $name, @lines) = @_;
    my $repo = $app->dir->child($name);
    my $cache = Path::Tiny->new(Caravan::Test::state_dir("cpan-archives"));
    my %paths;
    for (@lines) {
        my (undef, undef, $path) = split ' ';
        $paths{$path} = 1;
    }
    for my $path (sort keys %paths) {
        my $cached = $cache->child($path);
        unless ($cached->exists) {
            $cached->parent->mkpath;
            my $tmp = "$cached.$$";
            # retried: one dropped connection to CPAN shouldn't fail the suite
            system("curl", "-fsSL", "--retry", "3", "--retry-all-errors", "--retry-delay", "2", "-o", $tmp, "https://cpan.metacpan.org/authors/id/$path") == 0 or die "fetching $path failed";
            rename $tmp, $cached or die "rename $tmp: $!";
        }
        my $to = $repo->child("authors/id/$path");
        $to->parent->mkpath;
        $cached->copy($to);
    }
    my $text = join "", "File: 02packages.details.txt\n", "Line-Count: " . @lines . "\n", "\n", map "$_\n", @lines;
    $repo->child("modules")->mkpath;
    open my $gz, "|-", "gzip -c > " . $repo->child("modules/02packages.details.txt.gz") or die "gzip: $!";
    print $gz $text;
    close $gz or die "gzip failed";
    "./$name";
}

1;
