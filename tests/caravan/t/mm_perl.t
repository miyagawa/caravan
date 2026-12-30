# caravan: Makefile.PL runs with PERL=<the perl running it> in PERL_MM_OPT (mm-perl), so
# MakeMaker's find_perl doesn't start a shell and that perl again to check it. The Makefile's
# PERL is what find_perl picks without it; a PERL= in configure_args wins, and
# CARAVAN_DISABLE=mm-perl leaves PERL_MM_OPT as it was.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use IO::Compress::Gzip qw(gzip $GzipError);

delete local @ENV{qw(PERL_CPANM_OPT PERL_MM_OPT PERL_MB_OPT CARAVAN_DISABLE)};
local $ENV{CARAVAN_NO_AUDIT} = 1;

my $fixtures = Path::Tiny->tempdir;
my $record = $fixtures->child('record');
local $ENV{CARAVAN_TEST_MM_PERL_RECORD} = "$record";

# Caravan-Test-MMPerl, whose Makefile.PL records PERL_MM_OPT and $^X
my $build = $fixtures->child('build/Caravan-Test-MMPerl-1');
$build->child('lib/Caravan/Test')->mkpath;
$build->child('lib/Caravan/Test/MMPerl.pm')->spew(qq{package Caravan::Test::MMPerl;\nour \$VERSION = "1";\n1;\n});
$build->child('Makefile.PL')->spew(<<'PL');
use ExtUtils::MakeMaker;
open my $fh, '>', $ENV{CARAVAN_TEST_MM_PERL_RECORD} or die $!;
print $fh "PERL_MM_OPT=", ($ENV{PERL_MM_OPT} // ''), "\nX=$^X\n";
close $fh;
WriteMakefile(NAME => "Caravan::Test::MMPerl", VERSION_FROM => "lib/Caravan/Test/MMPerl.pm");
PL
my $authors = $fixtures->child('pan/authors/id/L/LO/LOCAL');
$authors->mkpath;
system("tar", "-C", $fixtures->child('build'), "-czf", $authors->child("Caravan-Test-MMPerl-1.tar.gz"), "Caravan-Test-MMPerl-1") == 0 or die "tar: $?";
$fixtures->child('pan/modules')->mkpath;
my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", 'Caravan::Test::MMPerl', 1, 'L/LO/LOCAL/Caravan-Test-MMPerl-1.tar.gz');
gzip \$text => $fixtures->child('pan/modules/02packages.details.txt.gz')->stringify or die $GzipError;
local $ENV{CARAVAN_DEFAULT_INDEX} = $fixtures->child('pan')->stringify;

# a fresh install of the dist: what Makefile.PL saw, and the PERL line of its Makefile
sub configure {
    my $args = shift;
    my $app = cli(clean => 1);
    $record->remove;
    $app->write_cpanfile("requires 'Caravan::Test::MMPerl'" . ($args ? ", configure_args => '$args'" : '') . ";\n");
    $app->run_ok("install");
    my %seen = map { /^(\w+)=(.*)$/ ? ($1, $2) : () } $record->lines({ chomp => 1 });
    my %env = $app->_env;
    my $makefile;
    Path::Tiny::path($env{CARAVAN_HOME})->visit(sub {
        $makefile = $_[0] if $_[0]->basename eq 'Makefile' && $_[0]->parent->basename eq 'Caravan-Test-MMPerl-1';
    }, { recurse => 1 });
    ok $makefile, "the build keeps its Makefile" or return \%seen;
    ($seen{makefile_perl}) = $makefile->slurp =~ /^PERL = (.*)$/m;
    return \%seen;
}

subtest 'PERL= goes first in PERL_MM_OPT' => sub {
    my $seen = configure();
    like $seen->{PERL_MM_OPT}, qr/^PERL=\Q$seen->{X}\E /, "PERL is the perl running Makefile.PL" or diag explain $seen;
    is $seen->{makefile_perl}, qq{"$seen->{X}"}, "the Makefile's PERL is what find_perl picks";
};

subtest 'CARAVAN_DISABLE=mm-perl' => sub {
    local $ENV{CARAVAN_DISABLE} = 'mm-perl';
    my $seen = configure();
    unlike $seen->{PERL_MM_OPT}, qr/\bPERL=/, "no PERL= in PERL_MM_OPT" or diag explain $seen;
    is $seen->{makefile_perl}, qq{"$seen->{X}"}, "the Makefile's PERL is the same";
};

subtest "a PERL= of the user's own wins" => sub {
    my $link = $fixtures->child('bin/perl-link');
    $link->parent->mkpath;
    symlink configure()->{X}, $link or die "symlink: $!";
    my $seen = configure("PERL=$link");
    is $seen->{makefile_perl}, qq{"$link"}, "the cpanfile's configure_args PERL= is the Makefile's" or diag explain $seen;
};

done_testing;
