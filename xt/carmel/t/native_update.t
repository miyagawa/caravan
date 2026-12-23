# copper: `copper update [Module ...]` moves modules in cpanfile.snapshot to the newest
# versions the cpanfile's ranges allow (like cargo update / bundle update), and installs.
use strict;
use Test::More;
use Copper::XT;
use Copper::XT::CLI 'carmel';

plan skip_all => "copper only" unless Copper::XT::is_copper();

my $copper = Copper::XT::copper_bin();
my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny', '< 0.31';\nrequires 'File::pushd';\n");

$app->cmd($copper, "update");
isnt $app->exit_code, 0;
like $app->stderr, qr/run `copper install` first/;

$app->cmd($copper, "install");
is $app->exit_code, 0 or diag $app->stderr;
$app->run_ok("update", 'Try::Tiny@0.28');    # carmel update pins it back
like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Try-Tiny-0\.28$/m;

$app->cmd($copper, "update", "Try::Tiny");
is $app->exit_code, 0 or diag $app->stderr;
my $snap = $app->dir->child('cpanfile.snapshot')->slurp;
like $snap, qr/^  Try-Tiny-0\.30$/m, "newest within the cpanfile's < 0.31, not the latest";
like $app->stderr . $app->stdout, qr/^ \+ Try-Tiny 0\.30$/m;

$app->cmd($copper, "update");
is $app->exit_code, 0;
is $app->dir->child('cpanfile.snapshot')->slurp, $snap, "nothing to update";

$app->cmd($copper, "update", "No::Such::Module");
isnt $app->exit_code, 0;
like $app->stderr, qr/No::Such::Module is not found in cpanfile or cpanfile\.snapshot/;

done_testing;
