# bead: `bead rollout [DIR]` is `bead install --frozen -L DIR` (DIR: local). It puts the
# snapshot's versions into DIR from the builds in the artifact repository, never resolves or
# writes the snapshot, and refuses a cpanfile the snapshot doesn't cover, no snapshot, and
# module arguments.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();

my $bead = Bead::XT::bead_bin();
my $app = cli();
$app->cmd_ok("git", "init", "-q", ".");
$app->write_cpanfile("requires 'Try::Tiny';\n");

$app->cmd($bead, "rollout");
isnt $app->exit_code, 0, "no snapshot: rollout fails";
like $app->stderr, qr/bead rollout .*cpanfile\.snapshot, and there's none here/, "... and says so";
ok !$app->dir->child('cpanfile.snapshot')->exists, "... without writing one";
ok !$app->dir->child('local')->exists, "... or local/";

$app->cmd($bead, "install");
is $app->exit_code, 0 or diag $app->stderr;
my $snap = $app->dir->child('cpanfile.snapshot')->slurp_raw;
my $lock = $app->dir->child('cpanfile.snapshot.sha256')->slurp_raw;

$app->cmd($bead, "rollout");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('local/lib/perl5/Try/Tiny.pm')->exists, "rollout fills local/";
ok $app->dir->child('local/.bead-rollout')->exists, "... and marks it";
like $app->stdout, qr/^Copied \d+ dists? into /m;
unlike $app->stdout . $app->stderr, qr/Successfully installed|\bbuilt \d+/, "... from the builds in the artifact repository";
is $app->dir->child('cpanfile.snapshot')->slurp_raw, $snap, "snapshot untouched";
is $app->dir->child('cpanfile.snapshot.sha256')->slurp_raw, $lock, "lock untouched";

# a named DIR, relative to where bead ran
$app->dir->child('sub')->mkpath;
$app->cmd("sh", "-c", "cd sub && exec $bead rollout extlib");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('sub/extlib/lib/perl5/Try/Tiny.pm')->exists, "rollout DIR fills DIR";
ok !$app->dir->child('sub/.bead')->exists, "... with the project's files at its root";
# DIR as an earlier rollout of other versions left it: replaced as a whole
$app->dir->child('sub/extlib/lib/perl5/Stray.pm')->spew("1;\n");
$app->dir->child('sub/extlib/.bead-rollout')->spew("Stray-1.0\n");
$app->cmd("sh", "-c", "cd sub && exec $bead rollout -q extlib");
is $app->exit_code, 0 or diag $app->stderr;
ok !$app->dir->child('sub/extlib/lib/perl5/Stray.pm')->exists, "... and makes it an exact copy";
ok $app->dir->child('sub/extlib/lib/perl5/Try/Tiny.pm')->exists, "... of the project";
is $app->dir->child('cpanfile.snapshot')->slurp_raw, $snap, "snapshot still untouched";

# a requirement the snapshot doesn't have
$app->write_cpanfile("requires 'Try::Tiny';\nrequires 'Hash::MultiValue';\n");
$app->cmd($bead, "rollout");
isnt $app->exit_code, 0, "changed cpanfile: rollout fails";
like $app->stderr, qr/Hash::MultiValue \(required by the cpanfile\) isn't in cpanfile\.snapshot/;
is $app->dir->child('cpanfile.snapshot')->slurp_raw, $snap, "snapshot byte-identical";
is $app->dir->child('cpanfile.snapshot.sha256')->slurp_raw, $lock, "lock byte-identical";
ok !$app->dir->child('local/lib/perl5/Hash/MultiValue.pm')->exists, "local/ not changed";

# modules and update-style options are refused
$app->cmd($bead, "rollout", "local", "Hash::MultiValue");
is $app->exit_code, 2, "rollout DIR Foo fails";
like $app->stderr, qr/takes no modules.*bead add Hash::MultiValue/s, "... and points to bead add";
$app->cmd($bead, "rollout", "Hash::MultiValue");
is $app->exit_code, 2, "rollout Foo::Bar fails";
$app->cmd($bead, "rollout", "--update");
isnt $app->exit_code, 0, "rollout --update fails";
$app->cmd($bead, "rollout", "--cooldown", "1d");
isnt $app->exit_code, 0, "rollout --cooldown fails";
is $app->dir->child('cpanfile.snapshot')->slurp_raw, $snap, "snapshot untouched by all that";

done_testing;
