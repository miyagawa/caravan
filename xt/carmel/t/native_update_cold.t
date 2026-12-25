# bead: a full `bead update` with an artifact repository that doesn't have the snapshot's builds (a fresh
# machine, another perl, a new BEAD_HOME) moves the dists the cpanfile doesn't name too.
# Its walk of the tree went through the artifacts, so it stopped at the cpanfile's own
# requirements, and every other dist stayed where the snapshot had it.
use strict;
use Test::More;
use File::Temp ();
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();
my $bead = Bead::XT::bead_bin();

my $app = cli();
# Test::Fatal requires Try::Tiny: a dist the cpanfile doesn't name
$app->write_cpanfile("requires 'Test::Fatal';\n");
$app->cmd_ok($bead, "install");
$app->cmd_ok($bead, "update", 'Try::Tiny@0.28');
like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Try-Tiny-0\.28$/m, "pinned back";

# the harness sets BEAD_HOME for each command: env sets the empty one after it
$app->cmd_ok("env", "BEAD_HOME=" . File::Temp::tempdir(CLEANUP => 1), $bead, "update");
like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Try-Tiny-0\.32$/m, "an empty artifact repository: the update moves Try::Tiny too"
  or diag $app->stdout . $app->stderr;

done_testing;
