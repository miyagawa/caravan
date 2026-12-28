# caravan: a relative CARAVAN_HOME or CARAVAN_CACHE_DIR is taken against the directory caravan started
# in (caravan and its builds change directory), and an empty one is unset.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $caravan = Caravan::Test::caravan_bin();
my $app = cli();
my $dir = $app->dir;

$dir->child("d/lib")->mkpath;
$dir->child("d/lib/Rel.pm")->spew("package Rel;\nour \$VERSION = '0.01';\n1;\n");
$dir->child("d/Makefile.PL")->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Rel", VERSION_FROM => "lib/Rel.pm");\n});

$app->cmd("env", "CARAVAN_HOME=relhome", "CARAVAN_CACHE_DIR=relcache", $caravan, "lib", "install", "-L", "$dir/lib1", "./d");
is $app->exit_code, 0, "a relative CARAVAN_HOME works" or diag $app->stderr;
unlike $app->stderr, qr/failed/, "the dist built" or diag $app->stderr;
ok -e $dir->child("lib1/lib/perl5/Rel.pm"), "and is installed";
ok -d $dir->child("relhome/builds"), "CARAVAN_HOME is under the starting directory";
ok !-e $dir->child("d/relhome"), "not under the build's";

my $home = $dir->child("fakehome");
$home->mkpath;
$app->cmd("env", "HOME=$home", "CARAVAN_HOME=", "CARAVAN_CACHE_DIR=", $caravan, "lib", "install", "-L", "$dir/lib2", "./d");
is $app->exit_code, 0, "an empty CARAVAN_HOME works" or diag $app->stderr;
unlike $app->stderr, qr/failed/, "the dist built" or diag $app->stderr;
ok -d $home->child(".caravan/builds"), "an empty CARAVAN_HOME is ~/.caravan";
ok !-e $dir->child("builds") && !-e $dir->child("cache"), "not the current directory";

done_testing;
