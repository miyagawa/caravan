# caravan: `caravan install` takes a cpanfile's test and develop requirements but not its
# recommends, and `caravan list` shows them. Ported from Carton xt/cli/deps_phase.t; its
# second block (cpanfile build requirements in local/ and the snapshot) goes: the main CLI
# leaves a cpanfile's build and configure requirements out by design.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $app = cli();
$app->write_cpanfile(<<EOF);
on test => sub {
    requires 'Test::NoWarnings';
    recommends 'Test::Pretty';
};
on develop => sub {
    requires 'Path::Tiny';
};
EOF

$app->run_ok("install");
$app->run_ok("list");
like $app->stdout, qr/^Test::NoWarnings \([\d.]+\)$/m, "the test requirement is listed";
like $app->stdout, qr/^Path::Tiny \([\d.]+\)$/m, "the develop requirement is listed";
unlike $app->stdout, qr/Test::Pretty/, "the recommendation isn't";

my $snapshot = $app->snapshot;
ok $snapshot->find('Test::NoWarnings'), "Test-NoWarnings is in the snapshot";
ok $snapshot->find('Path::Tiny'), "Path-Tiny is in the snapshot";
ok !$snapshot->find('Test::Pretty'), "Test-Pretty isn't";
$app->run_ok("exec", "perl", "-e", 'require Test::NoWarnings; require Path::Tiny; print "ok"');
is $app->stdout, "ok", "exec loads both";

done_testing;
