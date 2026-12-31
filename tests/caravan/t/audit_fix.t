# caravan: `caravan audit fix` (PER-118) updates the affected dists to the releases that fix their
# advisories, within the cpanfile's ranges, as npm audit fix does; a dist the cpanfile pins
# below the fix gets the `caravan add` line, and --force widens the range. Plack 1.0030 has
# advisories (CPANSA) that 1.0057 fixes.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $app = cli();
my $snap = sub { $app->dir->child('cpanfile.snapshot')->slurp };

# within the range
$app->write_cpanfile("requires 'Plack';\n");
$app->run_ok("install");
$app->run_ok("update", 'Plack@1.0030');
$app->run("audit");
is $app->exit_code, 1, "Plack 1.0030 is affected";
$app->run("audit", "fix");
is $app->exit_code, 0, "nothing is left open" or diag $app->stdout . $app->stderr;
unlike $snap->(), qr/^  Plack-1\.0030$/m, "--fix takes the release that fixes it";
like $app->stdout, qr/^Advisories fixed by this update:\n  Plack 1\.0030 -> \S+: \d+ advisor/m;
$app->run("audit", "fix");
like $app->stdout, qr/^No dist in cpanfile\.snapshot is affected/m, "nothing to fix";
$app->run("audit", "--fix");
like $app->stdout, qr/^No dist in cpanfile\.snapshot is affected/m, "1.0's audit --fix still works";

# the cpanfile pins it below the fix
$app->write_cpanfile("requires 'Plack', '== 1.0030';\n");
$app->run_ok("install");
like $snap->(), qr/^  Plack-1\.0030$/m;
$app->run("audit", "fix");
is $app->exit_code, 1, "still open";
like $app->stdout, qr/^No fix to take now$/m;
like $app->stdout, qr/Plack 1\.0030: .* held back by the cpanfile's Plack == 1\.0030; `caravan add 'Plack>=\S+'` to take it/, "the caravan add line";
is $app->dir->child('cpanfile')->slurp, "requires 'Plack', '== 1.0030';\n", "the cpanfile is left alone";
# 1.0's spelling: the same fix, ignoring --json as it did
$app->run("audit", "--fix", "--json");
is $app->exit_code, 1, "audit --fix --json: still open";
like $app->stdout, qr/^No fix to take now$/m, "audit --fix --json prints the fix's report, not JSON";

$app->run("audit", "fix", "--force");
is $app->exit_code, 0, "--force" or diag $app->stdout . $app->stderr;
unlike $app->dir->child('cpanfile')->slurp, qr/== 1\.0030/, "--force widens the range";
unlike $snap->(), qr/^  Plack-1\.0030$/m, "and takes the fix";

$app->run("audit", "--force");
isnt $app->exit_code, 0, "--force needs --fix";

done_testing;
