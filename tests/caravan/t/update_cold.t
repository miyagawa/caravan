# caravan: a full `caravan update` with an artifact repository that doesn't have the snapshot's builds (a fresh
# machine, another perl, a new CARAVAN_HOME) moves the dists the cpanfile doesn't name too.
# Its walk of the tree went through the artifacts, so it stopped at the cpanfile's own
# requirements, and every other dist stayed where the snapshot had it.
use strict;
use Test::More;
use version ();
use File::Temp ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $caravan = Caravan::Test::caravan_bin();

my $app = cli();
# Test::Fatal requires Try::Tiny: a dist the cpanfile doesn't name
$app->write_cpanfile("requires 'Test::Fatal';\n");
$app->run_ok("install");
$app->run_ok("update", 'Try::Tiny@0.28');
like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Try-Tiny-0\.28$/m, "pinned back";

# the harness sets CARAVAN_HOME for each command: env sets the empty one after it
$app->cmd_ok("env", "CARAVAN_HOME=" . File::Temp::tempdir(CLEANUP => 1), $caravan, "update");
# CPAN's latest, whatever it is now: newer than 0.28
my($moved) = $app->dir->child('cpanfile.snapshot')->slurp =~ /^  Try-Tiny-(\S+)$/m;
ok $moved && version->parse($moved) > version->parse('0.28'), "an empty artifact repository: the update moves Try::Tiny too"
  or diag $app->stdout . $app->stderr;

done_testing;
