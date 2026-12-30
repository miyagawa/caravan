# caravan: --cooldown / CARAVAN_COOLDOWN skips releases newer than N days (PER-91).
# The releases are a stand-in CPAN's (Caravan::Test::Web), dated as CPAN dates Try::Tiny's:
# 0.32 on 2024-08-16, 0.31 on 2021-11-23 (on BackPAN only, as on CPAN: MetaDB's history lists
# it, and MetaCPAN dates it). The clock is set by CARAVAN_COOLDOWN_NOW, so the test doesn't
# age, and a new release on CPAN doesn't change what it takes.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;


my $caravan = Caravan::Test::caravan_bin();
my $web = Caravan::Test::Web->new;
$web->release('Try-Tiny', '0.30', date => '2017-12-21T21:41:03');
$web->release('Try-Tiny', '0.31', date => '2021-11-23T05:03:47', hosts => ['backpan.perl.org']);
$web->release('Try-Tiny', '0.32', date => '2024-08-16T22:25:06');
local $ENV{CARAVAN_TEST_WEB} = $web->dir;
my $cpanfile = sub { "mirror '" . $web->mirror . "';\n$_[0]" };

my $app = cli(clean => 1);
my $snap = sub { $app->dir->child('cpanfile.snapshot')->slurp };

# the clock stands three days after 0.32's release: a 7d cooldown holds it back
local $ENV{CARAVAN_COOLDOWN_NOW} = 1723847106 + 3 * 86400;
my $days = 7;

$app->write_cpanfile($cpanfile->("requires 'Try::Tiny';\n"));
{
    # traced: when the pick is wrong, the trace shows which date ruled 0.31 out
    local $ENV{CARAVAN_TRACE} = 1;
    $app->run("install", "--cooldown", "${days}d");
}
my $ok = $app->exit_code == 0 && -e $app->dir->child('cpanfile.snapshot');
ok $ok, "install --cooldown";
like $ok ? $snap->() : '', qr/^  Try-Tiny-0\.31$/m, "the newest release older than the cooldown" or do {
    for my $f (glob $app->dir . "/.state/cache/release-dates-metacpan/*Try-Tiny*") {
        open my $fh, '<', $f; my $t = <$fh>; chomp $t;
        diag "cached: $f => $t (" . scalar(gmtime $t) . ")";
    }
    diag join "\n", grep /head |history|release\/|Skipping|Try-Tiny|^!/, split /\n/, $app->stderr . $app->stdout;
};

$app->run_ok("update");
like $app->stderr, qr/^ [+~] Try-Tiny (?:\S+ -> )?0\.32$/m, "no cooldown: the latest";

{
    local $ENV{CARAVAN_COOLDOWN} = "${days}d";
    $app->run_ok("install");
    like $snap->(), qr/^  Try-Tiny-0\.32$/m, "what the snapshot pins is never cooled down";

    {
        # PER-116: with an empty artifact repository too (a fresh CI machine), not "no older release fits"
        # the harness sets CARAVAN_HOME for each command: env sets the empty one after it
        require File::Temp;
        $app->cmd_ok("env", "CARAVAN_HOME=" . File::Temp::tempdir(CLEANUP => 1), $caravan, "install");
        like $snap->(), qr/^  Try-Tiny-0\.32$/m, "what the snapshot pins is never cooled down, from an empty artifact repository";
    }

    $app->run_ok("update");
    like $app->stderr, qr/^Skipping Try::Tiny 0\.32, released \d+ days ago \(cooldown ${days}d\)$/m, "CARAVAN_COOLDOWN";
    like $snap->(), qr/^  Try-Tiny-0\.32$/m, "an update never downgrades what the snapshot has";
}

# caravan list --outdated says why the update didn't take 0.32
$app->dir->child('cpanfile.snapshot')->remove;
$app->run_ok("install", "--cooldown", "${days}d");
like $snap->(), qr/^  Try-Tiny-0\.31$/m;
$app->run("list", "--outdated", "--cooldown", "${days}d");
like $app->stdout, qr/^Try-Tiny 0\.31 -> 0\.32 +held back by the cooldown \(\d+ days old; cooldown ${days}d\); `caravan update --cooldown-exempt Try::Tiny Try::Tiny` to take it$/m, "--outdated shows the cooldown, and how to take the release";

# ... and the command it prints takes it (PER-119: "Try-Tiny-0.32 (for Try::Tiny) didn't install")
$app->run("update", "--cooldown", "${days}d", "--cooldown-exempt", "Try::Tiny", "Try::Tiny");
is $app->exit_code, 0, "the hint's command" or diag $app->stderr;
like $snap->(), qr/^  Try-Tiny-0\.32$/m, "takes the release the cooldown held back";
$app->dir->child('cpanfile.snapshot')->remove;
$app->run_ok("install", "--cooldown", "${days}d");

# an exact version is taken as asked
$app->write_cpanfile($cpanfile->("requires 'Try::Tiny', '== 0.32';\n"));
$app->run_ok("install", "--cooldown", "${days}d");
like $snap->(), qr/^  Try-Tiny-0\.32$/m, "== is never cooled down";

# nothing old enough
$app->dir->child('cpanfile.snapshot')->remove;
$app->write_cpanfile($cpanfile->("requires 'Try::Tiny', '> 0.31';\n"));
$app->run("install", "--cooldown", "${days}d");
isnt $app->exit_code, 0;
like $app->stderr, qr/no release of Try::Tiny satisfies > 0\.31 and is older than the cooldown/;

# exempt: an urgent fix goes through
$app->run_ok("install", "--cooldown", "${days}d", "--cooldown-exempt", "Try::Tiny");
like $snap->(), qr/^  Try-Tiny-0\.32$/m, "--cooldown-exempt";

$app->run("install", "--cooldown", "7w");
isnt $app->exit_code, 0, "a bad duration";
like $app->stderr, qr/bad cooldown '7w'/;

$app->run("install", "--cooldown", "30d");
isnt $app->exit_code, 0, "longer than 7d";
like $app->stderr, qr/cooldown '30d' can't be more than 7d/;

done_testing;
