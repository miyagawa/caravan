# caravan: `requires 'perl'` in the cpanfile picks an installed perl that satisfies it, for
# exec and run from a subdirectory of the project too (they stay in the invocation
# directory, where ./cpanfile isn't): it picked the PATH perl there.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $caravan = Caravan::Test::caravan_bin();

my $app = cli(clean => 1);
# caravan's "5.98": the perl running the tests, behind a wrapper with its own path
my $managed = $app->dir->child(".state/caravan-home/perls/5.98.0.1/bin");
$managed->mkpath;
$managed->child("perl")->spew("#!/bin/sh\nexec $^X \"\$@\"\n");
chmod 0755, $managed->child("perl");

$app->write_cpanfile("requires 'perl', '5.098';\nrequires 'Try::Tiny';\n");
$app->run_ok("install");
$app->dir->child("sub")->mkpath;

$app->run("exec", "which", "perl");
like $app->stdout, qr{perls/5\.98\.0\.1/bin/perl$}m, "exec at the root: the perl the cpanfile requires";
# cmd_in_dir's environment puts CARAVAN_HOME under the directory it runs in: keep the project's
$app->cmd_in_dir("sub", "env", "CARAVAN_HOME=" . $app->dir->child(".state/caravan-home"), $caravan, "exec", "which", "perl");
like $app->stdout, qr{perls/5\.98\.0\.1/bin/perl$}m, "exec in a subdirectory: the same perl" or diag $app->stderr;

done_testing;
