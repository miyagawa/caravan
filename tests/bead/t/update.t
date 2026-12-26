# bead: `bead update [Module ...]` moves modules in cpanfile.snapshot to the newest
# versions the cpanfile's ranges allow (like cargo update / bundle update), and installs.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';


my $bead = Bead::Test::bead_bin();
my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny', '< 0.31';\nrequires 'File::pushd';\n");

$app->cmd($bead, "update");
isnt $app->exit_code, 0;
like $app->stderr, qr/run `bead install` first/;

$app->cmd($bead, "install");
is $app->exit_code, 0 or diag $app->stderr;
$app->run_ok("update", 'Try::Tiny@0.28');    # carmel update pins it back
like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Try-Tiny-0\.28$/m;

$app->cmd($bead, "update", "Try::Tiny");
is $app->exit_code, 0 or diag $app->stderr;
my $snap = $app->dir->child('cpanfile.snapshot')->slurp;
like $snap, qr/^  Try-Tiny-0\.30$/m, "newest within the cpanfile's < 0.31, not the latest";
like $app->stderr, qr/^ ~ Try-Tiny 0\.28 -> 0\.30$/m;

$app->cmd($bead, "update");
is $app->exit_code, 0;
is $app->dir->child('cpanfile.snapshot')->slurp, $snap, "nothing to update";

$app->cmd($bead, "update", "No::Such::Module");
isnt $app->exit_code, 0;
like $app->stderr, qr/No::Such::Module is not found in cpanfile or cpanfile\.snapshot/;

# a named module with no version of its own (Data::Printer::Common is undef in the index):
# the update moves its dist, and says so when there's nothing newer (Carton #218)
{
    my $app = cli();
    $app->write_cpanfile("requires 'Data::Printer', '== 1.001000';\n");
    $app->cmd($bead, "install");
    is $app->exit_code, 0 or diag $app->stderr;
    $app->write_cpanfile("requires 'Data::Printer::Common';\n");
    $app->cmd($bead, "update", "Data::Printer::Common");
    is $app->exit_code, 0 or diag $app->stderr;
    unlike $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Data-Printer-1\.001000$/m;
    like $app->stderr, qr/^ ~ Data-Printer 1\.001000 -> /m;
    $app->cmd($bead, "update", "Data::Printer::Common");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^Data::Printer::Common is up to date: Data-Printer-\S+ is the newest release$/m;
}

done_testing;
