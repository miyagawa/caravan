# `carton install --deployment` with a module the snapshot doesn't pin fails without
# naming --frozen, which is no option of Carton's
use strict;
use Test::More;
use Bead::Test::CLI 'carton';

my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny', '== 0.12';\n");
$app->run_ok("install");
$app->write_cpanfile("requires 'Try::Tiny', '== 0.12';\nrequires 'Class::Tiny', '== 1.003';\n");
$app->clean_local;

$app->run("install", "--deployment");
isnt $app->exit_code, 0, "install --deployment fails: Class::Tiny isn't in the snapshot";
unlike $app->stdout . $app->stderr, qr/--frozen/, "the error doesn't name --frozen";

done_testing;
