# bead: `carmel run COMMAND ARGS...` passes the command's arguments through, as
# `carmel exec` does: `--help`, `--version` and `-v` after the command are the
# command's, not carmel's
use strict;
use Test::More;
use Bead::Test::CLI 'carmel';

my $app = cli();
$app->write_cpanfile("requires 'strict';\n");
$app->write_file("argv.pl", 'print join("|", @ARGV), "\n";' . "\n");
$app->run_ok("install");

$app->run_ok("run", "perl", "--version");
like $app->stdout, qr/This is perl/, "perl --version is perl's";
unlike $app->stdout, qr/Carmel version/;

$app->run_ok("run", "perl", "-e", 'print "@ARGV"', "--", "-h", "--version", "-v");
is $app->stdout, "-h --version -v", "options after the command reach it";

$app->run_ok("run", "perl", "argv.pl", "--help", "-v");
is $app->stdout, "--help|-v\n", "a script's --help and -v are the script's";

$app->run_ok("run", "--", "perl", "argv.pl", "--help", "--version");
is $app->stdout, "--help|--version\n", "-- before the command ends carmel's options";

$app->run_ok("run", "-v", "perl", "argv.pl", "--help");
is $app->stdout, "--help\n", "carmel's options between run and the command stop at the command";

$app->run_ok("-v", "run", "perl", "-e", 'print "ok"');
is $app->stdout, "ok", "carmel's options before run still work";

$app->run("run", "--help");
is $app->exit_code, 1, "run --help exits 1, as Carmel's pod2usage(1)";
like $app->stdout, qr/Usage/, "run --help is carmel's help";

done_testing;
