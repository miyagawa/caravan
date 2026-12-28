# caravan: `caravan install --frozen --local` deploys. It puts the snapshot's versions into local/ from
# the builds in the artifact repository, never resolves or writes the snapshot, and refuses a
# cpanfile the snapshot doesn't cover, no snapshot, and module arguments. The old
# `caravan rollout` points to it.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use JSON::PP ();
use Path::Tiny ();


my $caravan = Caravan::Test::caravan_bin();
my $app = cli();
$app->cmd_ok("git", "init", "-q", ".");
$app->write_cpanfile("requires 'Try::Tiny';\n");

$app->run("install", "--frozen", "--local");
isnt $app->exit_code, 0, "no snapshot: install --frozen --local fails";
like $app->stderr, qr/caravan install --frozen installs cpanfile\.snapshot, and there's none here/, "... and says so";
ok !$app->dir->child('cpanfile.snapshot')->exists, "... without writing one";
ok !$app->dir->child('local')->exists, "... or local/";

$app->run("install");
is $app->exit_code, 0 or diag $app->stderr;
my $snap = $app->dir->child('cpanfile.snapshot')->slurp_raw;
my $lock = $app->dir->child('cpanfile.snapshot.sha256')->slurp_raw;

$app->run("install", "--frozen", "--local");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('local/lib/perl5/Try/Tiny.pm')->exists, "install --frozen --local fills local/";
ok $app->dir->child('local/.caravan-rollout')->exists, "... and marks it";
ok glob($app->dir . "/local/lib/perl5/*/.meta/Try-Tiny-*/install.json"), "... with the install records Carton reads";
like $app->stderr, qr/^Copied \d+ dists? into /m;
unlike $app->stdout . $app->stderr, qr/Successfully installed|\bbuilt \d+/, "... from the builds in the artifact repository";
is $app->dir->child('cpanfile.snapshot')->slurp_raw, $snap, "snapshot untouched";
is $app->dir->child('cpanfile.snapshot.sha256')->slurp_raw, $lock, "lock untouched";

# from a subdirectory: still the project's local/. As an earlier rollout of other versions
# left it, it's replaced as a whole
$app->dir->child('sub')->mkpath;
$app->dir->child('local/lib/perl5/Stray.pm')->spew("1;\n");
$app->dir->child('local/.caravan-rollout')->spew("Stray-1.0\n");
$app->cmd("sh", "-c", "cd sub && exec $caravan install --frozen -q --local");
is $app->exit_code, 0 or diag $app->stderr;
ok !$app->dir->child('local/lib/perl5/Stray.pm')->exists, "a changed local/ is made an exact copy";
ok $app->dir->child('local/lib/perl5/Try/Tiny.pm')->exists, "... of the project";
ok !$app->dir->child('sub/local')->exists, "... at the project's root";
ok !$app->dir->child('sub/.caravan')->exists;
is $app->dir->child('cpanfile.snapshot')->slurp_raw, $snap, "snapshot still untouched";

# another directory isn't taken (PER-207)
$app->run("install", "--frozen", "-L", "extlib");
is $app->exit_code, 2, "install --frozen -L DIR is refused";
like $app->stderr, qr/doesn't take -L extlib.*caravan install --local/s, "... and points to --local";
ok !$app->dir->child('extlib')->exists;

# a requirement the snapshot doesn't have
$app->write_cpanfile("requires 'Try::Tiny';\nrequires 'Hash::MultiValue';\n");
$app->run("install", "--frozen", "--local");
isnt $app->exit_code, 0, "changed cpanfile: install --frozen --local fails";
like $app->stderr, qr/Hash::MultiValue \(required by the cpanfile\) isn't in cpanfile\.snapshot/;
is $app->dir->child('cpanfile.snapshot')->slurp_raw, $snap, "snapshot byte-identical";
is $app->dir->child('cpanfile.snapshot.sha256')->slurp_raw, $lock, "lock byte-identical";
ok !$app->dir->child('local/lib/perl5/Hash/MultiValue.pm')->exists, "local/ not changed";

# modules are refused
$app->run("install", "--frozen", "--local", "Hash::MultiValue");
is $app->exit_code, 2, "install --frozen --local Foo fails";
like $app->stderr, qr/takes no modules.*caravan add Hash::MultiValue/s, "... and points to caravan add";

# the old deploy command points to the new one
for my $args (["rollout"], ["rollout", "extlib"], ["help", "rollout"]) {
    $app->run(@$args);
    is $app->exit_code, 2, "caravan @$args fails";
    like $app->stderr, qr/\Aerror: caravan rollout is now `caravan install --frozen --local`/m, "... and points to install"
        or diag $app->stderr;
}
is $app->dir->child('cpanfile.snapshot')->slurp_raw, $snap, "snapshot untouched by all that";

# local/ has the install records Carton builds cpanfile.snapshot from (from Carton's
# install_meta test): install.json with the dist, its PAUSE path and what it provides, and
# MYMETA.json beside it
my $meta = cli();
$meta->write_cpanfile("requires 'Try::Tiny', '== 0.12';\n");
$meta->run_ok("install", "--local");
my ($record) = glob $meta->dir . "/local/lib/perl5/*/.meta/Try-Tiny-0.12/install.json";
ok $record && -f $record, "install.json in local/'s .meta";
my $json = $record ? JSON::PP::decode_json(Path::Tiny::path($record)->slurp_raw) : {};
is $json->{dist}, "Try-Tiny-0.12";
is $json->{pathname}, "D/DO/DOY/Try-Tiny-0.12.tar.gz";
ok exists $json->{provides}{"Try::Tiny"}, "provides Try::Tiny";
(my $mymeta = $record // "") =~ s/install\.json$/MYMETA.json/;
ok -f $mymeta, "MYMETA.json beside it";

done_testing;
