# bead: bead list --outdated, newer releases and what keeps them out (PER-77)
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();

my $bead = Bead::XT::bead_bin();
my $app = cli();

# Try::Tiny held back by the cpanfile; Test::Fatal is the latest
$app->write_cpanfile("requires 'Try::Tiny', '< 0.32';\nrequires 'Test::Fatal';\n");
$app->cmd_ok($bead, "install");
$app->cmd($bead, "list", "--outdated");
is $app->exit_code, 1, "out of date: exit 1";
like $app->stdout, qr/^Try-Tiny 0\.31 -> 0\.3\d+ +held back by the cpanfile's Try::Tiny < 0\.32; `bead add 'Try::Tiny>=0\.3\d+'` to take it$/m;
unlike $app->stdout, qr/Test-Fatal/, "the latest isn't listed";

# a looser range: bead update would take it
$app->write_cpanfile("requires 'Try::Tiny', '0.30';\nrequires 'Test::Fatal';\n");
$app->cmd($bead, "list", "--outdated");
like $app->stdout, qr/^Try-Tiny 0\.31 -> 0\.3\d+ +`bead update Try::Tiny` takes it$/m;

$app->cmd_ok($bead, "update");
$app->cmd_ok($bead, "list", "--outdated");
like $app->stdout, qr/^Every dist in cpanfile\.snapshot is the latest release$/m;

done_testing;
