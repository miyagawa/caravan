# bead: `requires 'perl'` in the cpanfile picks an installed perl that satisfies it, for
# exec and run from a subdirectory of the project too (they stay in the invocation
# directory, where ./cpanfile isn't): it picked the PATH perl there.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();
my $bead = Bead::XT::bead_bin();

my $app = cli(clean => 1);
# bead's "5.99": the perl running the tests, behind a wrapper with its own path
my $managed = $app->dir->child(".state/bead-home/perls/5.99.0.1/bin");
$managed->mkpath;
$managed->child("perl")->spew("#!/bin/sh\nexec $^X \"\$@\"\n");
chmod 0755, $managed->child("perl");

$app->write_cpanfile("requires 'perl', '5.099';\nrequires 'Try::Tiny';\n");
$app->cmd_ok($bead, "install");
$app->dir->child("sub")->mkpath;

$app->cmd($bead, "exec", "which", "perl");
like $app->stdout, qr{perls/5\.99\.0\.1/bin/perl$}m, "exec at the root: the perl the cpanfile requires";
# cmd_in_dir's environment puts BEAD_HOME under the directory it runs in: keep the project's
$app->cmd_in_dir("sub", "env", "BEAD_HOME=" . $app->dir->child(".state/bead-home"), $bead, "exec", "which", "perl");
like $app->stdout, qr{perls/5\.99\.0\.1/bin/perl$}m, "exec in a subdirectory: the same perl" or diag $app->stderr;

done_testing;
