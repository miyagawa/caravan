# bead: a relative BEAD_HOME or BEAD_CACHE_DIR is taken against the directory bead started
# in (bead and its builds change directory), and an empty one is unset.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $app = cli();
my $dir = $app->dir;

$dir->child("d/lib")->mkpath;
$dir->child("d/lib/Rel.pm")->spew("package Rel;\nour \$VERSION = '0.01';\n1;\n");
$dir->child("d/Makefile.PL")->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Rel", VERSION_FROM => "lib/Rel.pm");\n});

$app->cmd("env", "BEAD_HOME=relhome", "BEAD_CACHE_DIR=relcache", $bead, "lib", "install", "-L", "$dir/lib1", "./d");
is $app->exit_code, 0, "a relative BEAD_HOME works" or diag $app->stderr;
unlike $app->stderr, qr/failed/, "the dist built" or diag $app->stderr;
ok -e $dir->child("lib1/lib/perl5/Rel.pm"), "and is installed";
ok -d $dir->child("relhome/builds"), "BEAD_HOME is under the starting directory";
ok !-e $dir->child("d/relhome"), "not under the build's";

my $home = $dir->child("fakehome");
$home->mkpath;
$app->cmd("env", "HOME=$home", "BEAD_HOME=", "BEAD_CACHE_DIR=", $bead, "lib", "install", "-L", "$dir/lib2", "./d");
is $app->exit_code, 0, "an empty BEAD_HOME works" or diag $app->stderr;
unlike $app->stderr, qr/failed/, "the dist built" or diag $app->stderr;
ok -d $home->child(".bead/builds"), "an empty BEAD_HOME is ~/.bead";
ok !-e $dir->child("builds") && !-e $dir->child("cache"), "not the current directory";

done_testing;
