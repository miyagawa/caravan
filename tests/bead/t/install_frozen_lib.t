# bead: `bead install --frozen -L DIR` deploys. It puts the snapshot's versions into DIR from
# the builds in the artifact repository, never resolves or writes the snapshot, and refuses a
# cpanfile the snapshot doesn't cover, no snapshot, and module arguments. The old
# `bead rollout` points to it.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';


my $bead = Bead::Test::bead_bin();
my $app = cli();
$app->cmd_ok("git", "init", "-q", ".");
$app->write_cpanfile("requires 'Try::Tiny';\n");

$app->cmd($bead, "install", "--frozen", "-L", "local");
isnt $app->exit_code, 0, "no snapshot: install --frozen -L fails";
like $app->stderr, qr/bead install --frozen installs cpanfile\.snapshot, and there's none here/, "... and says so";
ok !$app->dir->child('cpanfile.snapshot')->exists, "... without writing one";
ok !$app->dir->child('local')->exists, "... or local/";

$app->cmd($bead, "install");
is $app->exit_code, 0 or diag $app->stderr;
my $snap = $app->dir->child('cpanfile.snapshot')->slurp_raw;
my $lock = $app->dir->child('cpanfile.snapshot.sha256')->slurp_raw;

$app->cmd($bead, "install", "--frozen", "-L", "local");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('local/lib/perl5/Try/Tiny.pm')->exists, "install --frozen -L local fills local/";
ok $app->dir->child('local/.bead-rollout')->exists, "... and marks it";
like $app->stdout, qr/^Copied \d+ dists? into /m;
unlike $app->stdout . $app->stderr, qr/Successfully installed|\bbuilt \d+/, "... from the builds in the artifact repository";
is $app->dir->child('cpanfile.snapshot')->slurp_raw, $snap, "snapshot untouched";
is $app->dir->child('cpanfile.snapshot.sha256')->slurp_raw, $lock, "lock untouched";

# a named DIR, relative to where bead ran
$app->dir->child('sub')->mkpath;
$app->cmd("sh", "-c", "cd sub && exec $bead install --frozen -L extlib");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('sub/extlib/lib/perl5/Try/Tiny.pm')->exists, "-L DIR fills DIR";
ok !$app->dir->child('sub/.bead')->exists, "... with the project's files at its root";
# DIR as an earlier rollout of other versions left it: replaced as a whole
$app->dir->child('sub/extlib/lib/perl5/Stray.pm')->spew("1;\n");
$app->dir->child('sub/extlib/.bead-rollout')->spew("Stray-1.0\n");
$app->cmd("sh", "-c", "cd sub && exec $bead install --frozen -q -L extlib");
is $app->exit_code, 0 or diag $app->stderr;
ok !$app->dir->child('sub/extlib/lib/perl5/Stray.pm')->exists, "... and makes it an exact copy";
ok $app->dir->child('sub/extlib/lib/perl5/Try/Tiny.pm')->exists, "... of the project";
is $app->dir->child('cpanfile.snapshot')->slurp_raw, $snap, "snapshot still untouched";

# a requirement the snapshot doesn't have
$app->write_cpanfile("requires 'Try::Tiny';\nrequires 'Hash::MultiValue';\n");
$app->cmd($bead, "install", "--frozen", "-L", "local");
isnt $app->exit_code, 0, "changed cpanfile: install --frozen -L fails";
like $app->stderr, qr/Hash::MultiValue \(required by the cpanfile\) isn't in cpanfile\.snapshot/;
is $app->dir->child('cpanfile.snapshot')->slurp_raw, $snap, "snapshot byte-identical";
is $app->dir->child('cpanfile.snapshot.sha256')->slurp_raw, $lock, "lock byte-identical";
ok !$app->dir->child('local/lib/perl5/Hash/MultiValue.pm')->exists, "local/ not changed";

# modules are refused
$app->cmd($bead, "install", "--frozen", "-L", "local", "Hash::MultiValue");
is $app->exit_code, 2, "install --frozen -L DIR Foo fails";
like $app->stderr, qr/takes no modules.*bead add Hash::MultiValue/s, "... and points to bead add";

# the old deploy command points to the new one
for my $args (["rollout"], ["rollout", "extlib"], ["help", "rollout"]) {
    $app->cmd($bead, @$args);
    is $app->exit_code, 2, "bead @$args fails";
    like $app->stderr, qr/\Aerror: bead rollout is now `bead install --frozen -L local`/m, "... and points to install"
        or diag $app->stderr;
}
is $app->dir->child('cpanfile.snapshot')->slurp_raw, $snap, "snapshot untouched by all that";

done_testing;
