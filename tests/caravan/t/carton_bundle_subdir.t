# caravan: `caravan package` run in a subdirectory writes the project's vendor/cache (next to
# the cpanfile, where `caravan install --cached` reads it), not one in the subdirectory, and
# `caravan install --cached` finds it from the subdirectory. Ported from Carton's
# bundle_subdir.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny', '== 0.12';\n");
$app->run_ok("install");
$app->dir->child('x')->mkpath;

$app->run_in_dir('x' => 'package');
is $app->exit_code, 0, "package succeeds in a subdirectory" or diag $app->stderr;
ok -f $app->dir->child("vendor/cache/authors/id/D/DO/DOY/Try-Tiny-0.12.tar.gz"), "the dist is in the project's vendor/cache";
ok !-e $app->dir->child("x/vendor"), "no vendor/ in the subdirectory";

$app->run_in_dir('x' => 'install', '--cached', '--local');
is $app->exit_code, 0, "install --cached finds it from the subdirectory" or diag $app->stderr;
ok -f $app->dir->child("local/lib/perl5/Try/Tiny.pm"), "... and installs into the project's local/";
ok !-e $app->dir->child("x/local"), "... not one in the subdirectory";
$app->run_in_dir('x' => 'exec', 'perl', '-MTry::Tiny', '-e', 'print Try::Tiny->VERSION');
is $app->stdout, "0.12", "exec in the subdirectory loads Try::Tiny 0.12" or diag $app->stderr;

done_testing;
