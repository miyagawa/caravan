# caravan: caravan list --outdated, newer releases and what keeps them out (PER-77)
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';


my $app = cli();

# Try::Tiny held back by the cpanfile; Test::Fatal is the latest
$app->write_cpanfile("requires 'Try::Tiny', '< 0.32';\nrequires 'Test::Fatal';\n");
$app->run_ok("install");
$app->run("list", "--outdated");
is $app->exit_code, 1, "out of date: exit 1";
like $app->stdout, qr/^Try-Tiny 0\.31 -> 0\.3\d+ +held back by the cpanfile's Try::Tiny < 0\.32; `caravan add 'Try::Tiny>=0\.3\d+'` to take it$/m;
unlike $app->stdout, qr/Test-Fatal/, "the latest isn't listed";

# a looser range: caravan update would take it
$app->write_cpanfile("requires 'Try::Tiny', '0.30';\nrequires 'Test::Fatal';\n");
$app->run("list", "--outdated");
like $app->stdout, qr/^Try-Tiny 0\.31 -> 0\.3\d+ +`caravan update Try::Tiny` takes it$/m;

$app->run_ok("update");
$app->run_ok("list", "--outdated");
like $app->stdout, qr/^Every dist in cpanfile\.snapshot is the latest release$/m;

done_testing;
