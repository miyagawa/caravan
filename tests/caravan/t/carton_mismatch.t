# caravan: exact pins of a dual-life core module (Data::Dumper) and of a CPAN one install
# those versions, and `caravan install --frozen` takes them as they are. Ported from Carton
# xt/cli/mismatch.t (`carton check` is `caravan install --frozen`).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $app = cli();
$app->write_cpanfile(<<EOF);
requires 'Data::Dumper' => '== 2.139';
requires 'Test::Differences' => '== 0.61';
EOF

$app->run_ok("install");
$app->run_ok("list");
like $app->stdout, qr/^Data::Dumper \(2\.139\)$/m;
like $app->stdout, qr/^Test::Differences \(0\.61\)$/m;
my $snapshot = $app->snapshot;
is $snapshot->find('Data::Dumper')->name, 'Data-Dumper-2.139', "the snapshot has Data-Dumper-2.139";
is $snapshot->find('Test::Differences')->name, 'Test-Differences-0.61', "and Test-Differences-0.61";

$app->run_ok("install", "--frozen");
$app->run_ok("exec", "perl", "-MData::Dumper", "-MTest::Differences", "-e", 'print Data::Dumper->VERSION, " ", Test::Differences->VERSION');
is $app->stdout, "2.139 0.61", "exec loads the pinned versions";

done_testing;
