# bead: `carmel run COMMAND ARGS...` passes the command's options through: `--version`
# and `-h` after the command are the command's, not carmel's
use strict;
use Test::More;
use Bead::Test::CLI 'carmel';

my $app = cli();
$app->write_cpanfile("requires 'strict';\n");
$app->run_ok("install");

$app->run_ok("run", "perl", "--version");
like $app->stdout, qr/This is perl/, "perl --version is perl's";
unlike $app->stdout, qr/Carmel version/;

$app->run_ok("run", "perl", "-e", 'print "@ARGV"', "--", "-h", "--version", "-v");
is $app->stdout, "-h --version -v", "options after the command reach it";

$app->run_ok("-v", "run", "perl", "-e", 'print "ok"');
is $app->stdout, "ok", "carmel's own options before run still work";

done_testing;
