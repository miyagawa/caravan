# bead: `bead audit --fix` (PER-118) updates the affected dists to the releases that fix their
# advisories, within the cpanfile's ranges, as npm audit fix does; a dist the cpanfile pins
# below the fix gets the `bead add` line, and --force widens the range. Plack 1.0030 has
# advisories (CPANSA) that 1.0057 fixes.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();
my $bead = Bead::XT::bead_bin();
my $app = cli();
my $snap = sub { $app->dir->child('cpanfile.snapshot')->slurp };

# within the range
$app->write_cpanfile("requires 'Plack';\n");
$app->cmd_ok($bead, "install");
$app->cmd_ok($bead, "update", 'Plack@1.0030');
$app->cmd($bead, "audit");
is $app->exit_code, 1, "Plack 1.0030 is affected";
$app->cmd($bead, "audit", "--fix");
is $app->exit_code, 0, "nothing is left open" or diag $app->stdout . $app->stderr;
unlike $snap->(), qr/^  Plack-1\.0030$/m, "--fix takes the release that fixes it";
like $app->stdout, qr/^Advisories fixed by this update:\n  Plack 1\.0030 -> \S+: \d+ advisor/m;
$app->cmd($bead, "audit", "--fix");
like $app->stdout, qr/^No dist in cpanfile\.snapshot is affected/m, "nothing to fix";

# the cpanfile pins it below the fix
$app->write_cpanfile("requires 'Plack', '== 1.0030';\n");
$app->cmd_ok($bead, "install");
like $snap->(), qr/^  Plack-1\.0030$/m;
$app->cmd($bead, "audit", "--fix");
is $app->exit_code, 1, "still open";
like $app->stdout, qr/^No fix to take now$/m;
like $app->stdout, qr/Plack 1\.0030: .* held back by the cpanfile's Plack == 1\.0030; `bead add 'Plack>=\S+'` to take it/, "the bead add line";
is $app->dir->child('cpanfile')->slurp, "requires 'Plack', '== 1.0030';\n", "the cpanfile is left alone";

$app->cmd($bead, "audit", "--fix", "--force");
is $app->exit_code, 0, "--force" or diag $app->stdout . $app->stderr;
unlike $app->dir->child('cpanfile')->slurp, qr/== 1\.0030/, "--force widens the range";
unlike $snap->(), qr/^  Plack-1\.0030$/m, "and takes the fix";

$app->cmd($bead, "audit", "--force");
isnt $app->exit_code, 0, "--force needs --fix";

done_testing;
