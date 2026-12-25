# bead: --cooldown / BEAD_COOLDOWN skips releases newer than N days (PER-91).
# Try-Tiny 0.32 was released on 2024-08-16, 0.31 on 2021-11-23 (it's on BackPAN only: MetaDB's
# history lists it, and MetaCPAN dates it). The clock is set by
# BEAD_COOLDOWN_NOW, so the test doesn't age.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();

my $bead = Bead::XT::bead_bin();
my $app = cli();
my $snap = sub { $app->dir->child('cpanfile.snapshot')->slurp };

# the clock stands three days after 0.32's release: a 7d cooldown holds it back
local $ENV{BEAD_COOLDOWN_NOW} = 1723847106 + 3 * 86400;
my $days = 7;

$app->write_cpanfile("requires 'Try::Tiny';\n");
{
    # traced: when the pick is wrong, the trace shows which date ruled 0.31 out
    local $ENV{BEAD_TRACE} = 1;
    $app->cmd($bead, "install", "--cooldown", "${days}d");
}
my $ok = $app->exit_code == 0 && -e $app->dir->child('cpanfile.snapshot');
ok $ok, "install --cooldown";
like $ok ? $snap->() : '', qr/^  Try-Tiny-0\.31$/m, "the newest release older than the cooldown" or do {
    for my $f (glob "$Bead::XT::XT/.tmp/cache/release-dates-metacpan/*Try-Tiny*") {
        open my $fh, '<', $f; my $t = <$fh>; chomp $t;
        diag "cached: $f => $t (" . scalar(gmtime $t) . ")";
    }
    diag join "\n", grep /head |history|release\/|Skipping|Try-Tiny|^!/, split /\n/, $app->stderr . $app->stdout;
};

$app->cmd_ok($bead, "update");
like $app->stdout, qr/^ \+ Try-Tiny 0\.32$/m, "no cooldown: the latest";

{
    local $ENV{BEAD_COOLDOWN} = "${days}d";
    $app->cmd_ok($bead, "install");
    like $snap->(), qr/^  Try-Tiny-0\.32$/m, "what the snapshot pins is never cooled down";

    {
        # PER-116: with an empty artifact repository too (a fresh CI machine), not "no older release fits"
        # the harness sets BEAD_HOME for each command: env sets the empty one after it
        require File::Temp;
        $app->cmd_ok("env", "BEAD_HOME=" . File::Temp::tempdir(CLEANUP => 1), $bead, "install");
        like $snap->(), qr/^  Try-Tiny-0\.32$/m, "what the snapshot pins is never cooled down, from an empty artifact repository";
    }

    $app->cmd_ok($bead, "update");
    like $app->stdout, qr/^Skipping Try::Tiny 0\.32, released \d+ days ago \(cooldown ${days}d\)$/m, "BEAD_COOLDOWN";
    like $snap->(), qr/^  Try-Tiny-0\.32$/m, "an update never downgrades what the snapshot has";
}

# bead list --outdated says why the update didn't take 0.32
$app->dir->child('cpanfile.snapshot')->remove;
$app->cmd_ok($bead, "install", "--cooldown", "${days}d");
like $snap->(), qr/^  Try-Tiny-0\.31$/m;
$app->cmd($bead, "list", "--outdated", "--cooldown", "${days}d");
like $app->stdout, qr/^Try-Tiny 0\.31 -> 0\.32 +held back by the cooldown \(\d+ days old; cooldown ${days}d\); `bead update --cooldown-exempt Try::Tiny Try::Tiny` to take it$/m, "--outdated shows the cooldown, and how to take the release";

# ... and the command it prints takes it (PER-119: "Try-Tiny-0.32 (for Try::Tiny) didn't install")
$app->cmd($bead, "update", "--cooldown", "${days}d", "--cooldown-exempt", "Try::Tiny", "Try::Tiny");
is $app->exit_code, 0, "the hint's command" or diag $app->stderr;
like $snap->(), qr/^  Try-Tiny-0\.32$/m, "takes the release the cooldown held back";
$app->dir->child('cpanfile.snapshot')->remove;
$app->cmd_ok($bead, "install", "--cooldown", "${days}d");

# an exact version is taken as asked
$app->write_cpanfile("requires 'Try::Tiny', '== 0.32';\n");
$app->cmd_ok($bead, "install", "--cooldown", "${days}d");
like $snap->(), qr/^  Try-Tiny-0\.32$/m, "== is never cooled down";

# nothing old enough
$app->dir->child('cpanfile.snapshot')->remove;
$app->write_cpanfile("requires 'Try::Tiny', '> 0.31';\n");
$app->cmd($bead, "install", "--cooldown", "${days}d");
isnt $app->exit_code, 0;
like $app->stderr, qr/no release of Try::Tiny satisfies > 0\.31 and is older than the cooldown/;

# exempt: an urgent fix goes through
$app->cmd_ok($bead, "install", "--cooldown", "${days}d", "--cooldown-exempt", "Try::Tiny");
like $snap->(), qr/^  Try-Tiny-0\.32$/m, "--cooldown-exempt";

$app->cmd($bead, "install", "--cooldown", "7w");
isnt $app->exit_code, 0, "a bad duration";
like $app->stderr, qr/bad cooldown '7w'/;

$app->cmd($bead, "install", "--cooldown", "30d");
isnt $app->exit_code, 0, "longer than 7d";
like $app->stderr, qr/cooldown '30d' is longer than the most, 7d/;

done_testing;
