# bead: bead test-deps pins the test suites' requirements in cpanfile.snapshot, installs
# keep them, a full update lets them go (PER-75). Cookie::Baker's tests require Test::Time.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';


my $bead = Bead::Test::bead_bin();
my $app = cli();
my $snap = sub { $app->dir->child('cpanfile.snapshot')->slurp };

$app->write_cpanfile("requires 'Cookie::Baker';\n");
$app->cmd_ok($bead, "install");
unlike $snap->(), qr/Test-Time/, "an install doesn't resolve test requirements";

$app->cmd_ok($bead, "test-deps", "Cookie::Baker");
like $app->stdout, qr/^Pinned the test suites' requirements in cpanfile\.snapshot:\n \+ Test-Time /m;
like $app->stdout, qr/^Testing Cookie-Baker-[\d.]+ \.\.\. OK/m;
like $app->stdout, qr/^All 1 passed$/m;
like $snap->(), qr/^  Test-Time-/m, "pinned";
like $app->dir->child('cpanfile.snapshot.sha256')->slurp, qr{Test-Time-[\d.]+\.tar\.gz$}m, "with its digest";

$app->cmd_ok($bead, "install");
unlike $app->stdout, qr/Test-Time/, "install doesn't report a change";
like $snap->(), qr/^  Test-Time-/m, "and keeps the pin";
like $app->dir->child('cpanfile.snapshot.sha256')->slurp, qr/Test-Time/, "and its digest";

$app->cmd_ok($bead, "test-deps", "Cookie::Baker");
unlike $app->stdout, qr/Pinned/, "a second run tests against the same set";

# the output level, before or after the command: the suites still run
$app->cmd_ok($bead, "test-deps", "-v", "Cookie::Baker");
like $app->stdout, qr/^Testing Cookie-Baker-[\d.]+ \.\.\. OK/m, "bead test-deps -v runs the suite" or diag $app->stdout, $app->stderr;
$app->cmd_ok($bead, "-q", "test-deps", "Cookie::Baker");
is $app->stdout, "", "bead -q test-deps runs it too, printing only failures" or diag $app->stderr;
$app->cmd($bead, "test-deps", "-j", "bad");
is $app->exit_code, 2, "a bad -j is a usage error";
like $app->stderr, qr/^error: invalid value 'bad' for '--jobs <JOBS>'/;

$app->cmd_ok($bead, "update");
like $app->stderr, qr/^ - Test-Time /m, "a full update lets it go";
unlike $snap->(), qr/Test-Time/;

$app->cmd($bead, "test-deps", "No::Such");
isnt $app->exit_code, 0;
like $app->stderr, qr/no test suite for No::Such in the project's dependencies/;

done_testing;
