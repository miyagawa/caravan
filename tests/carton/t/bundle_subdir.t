# `carton bundle` run in a subdirectory writes the project's vendor/cache (next to the
# cpanfile, where `carton install --cached` reads it), not one in the subdirectory
use strict;
use Test::More;
use Bead::Test::CLI 'carton';

my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny', '== 0.12';\n");
$app->run_ok("install");
$app->dir->child('x')->mkpath;

$app->run_in_dir('x' => 'bundle');
is $app->exit_code, 0, "bundle succeeds in a subdirectory" or diag $app->stderr;
ok -f $app->dir->child("vendor/cache/authors/id/D/DO/DOY/Try-Tiny-0.12.tar.gz"), "the dist is in the project's vendor/cache";
ok !-e $app->dir->child("x/vendor"), "no vendor/ in the subdirectory";

$app->clean_local;
$app->run_in_dir('x' => 'install', '--cached');
is $app->exit_code, 0, "install --cached finds it from the subdirectory" or diag $app->stderr;

done_testing;
