# bead: bead list --outdated --dev, newer developer releases on MetaCPAN (PER-223, Carton #296).
# They show only with --dev, don't make it exit 1, and one no newer than the newest stable
# release isn't shown. The releases are a stand-in CPAN (Bead::Test::Web).
use strict;
use Test::More;
use POSIX ();
use Bead::Test;
use Bead::Test::CLI 'carmel';
use Bead::Test::Web;

my $bead = Bead::Test::bead_bin();
my $web = Bead::Test::Web->new;
$web->release('Bead-Test-DevOnly', '1.0');
$web->dev_release('Bead-Test-DevOnly', '1.1_01');
$web->release('Bead-Test-DevOld', '1.0');
$web->dev_release('Bead-Test-DevOld', '1.5-TRIAL');
$web->release('Bead-Test-DevBoth', '1.0');
$web->dev_release('Bead-Test-DevBoth', '3.0-TRIAL', date => POSIX::strftime('%Y-%m-%dT%H:%M:%S', gmtime(time - 86400)));
local $ENV{BEAD_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;

subtest 'only a newer developer release' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::Test::DevOnly';\n");
    $app->cmd_ok($bead, "install");
    $app->cmd($bead, "list", "--outdated");
    is $app->exit_code, 0, "up to date: exit 0" or diag $app->stdout, $app->stderr;
    like $app->stdout, qr/^Every dist in cpanfile\.snapshot is the latest release$/m;
    unlike $app->stdout, qr/1\.1_01/, "no developer release without --dev";

    $app->cmd($bead, "list", "--outdated", "--dev");
    is $app->exit_code, 0, "a developer release alone: still exit 0" or diag $app->stdout, $app->stderr;
    like $app->stdout, qr/^Bead-Test-DevOnly 1\.0 -> 1\.1_01  a developer release; `bead update Bead::Test::DevOnly\@1\.1_01` takes it$/m, "--dev shows it" or diag $app->stdout, $app->stderr;
    like $app->stdout, qr/^Every dist in cpanfile\.snapshot is the latest stable release$/m;

    $app->cmd($bead, "list", "--dev");
    is $app->exit_code, 2, "--dev needs --outdated";
};

subtest 'with newer stable releases' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::Test::DevOld';\nrequires 'Bead::Test::DevBoth';\n");
    $app->cmd_ok($bead, "install");
    # 2.0 of each comes out after the install
    $web->release('Bead-Test-DevOld', '2.0');
    $web->release('Bead-Test-DevBoth', '2.0');
    $app->cmd($bead, "list", "--outdated", "--dev");
    is $app->exit_code, 1, "out of date: exit 1" or diag $app->stdout, $app->stderr;
    like $app->stdout, qr/^Bead-Test-DevOld 1\.0 -> 2\.0 +`bead update Bead::Test::DevOld` takes it$/m;
    unlike $app->stdout, qr/1\.5/, "a developer release older than the newest stable isn't shown";
    like $app->stdout, qr/^Bead-Test-DevBoth 1\.0 -> 2\.0 +`bead update Bead::Test::DevBoth` takes it\n +developer release 3\.0-TRIAL; `bead update Bead::Test::DevBoth\@3\.0` takes it$/m, "one newer than the stable: under its line" or diag $app->stdout;

    # the cooldown doesn't hide it, but says so
    $app->cmd($bead, "list", "--outdated", "--dev", "--cooldown", "3d");
    like $app->stdout, qr/^ +developer release 3\.0-TRIAL, within the cooldown \(\d+ hours old; cooldown 3d\); `bead update --cooldown-exempt Bead::Test::DevBoth Bead::Test::DevBoth\@3\.0` takes it$/m, "within the cooldown" or diag $app->stdout;
};

# a DarkPAN as the default index: MetaCPAN isn't asked
subtest 'DarkPAN default index' => sub {
    my $dark = Bead::Test::Web->new;
    $dark->release('Bead-Test-DevOnly', '1.0');
    $dark->dev_release('Bead-Test-DevOnly', '1.1_01');
    (my $darkpan = $dark->mirror) =~ s{/cpan\.metacpan\.org$}{/darkpan};
    rename "$dark->{dir}/cpan.metacpan.org", "$dark->{dir}/darkpan" or die $!;
    local $ENV{BEAD_TEST_WEB} = $dark->dir;
    local $ENV{BEAD_DEFAULT_INDEX} = $darkpan;
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$darkpan';\nrequires 'Bead::Test::DevOnly';\n");
    $app->cmd_ok($bead, "install");
    $app->cmd($bead, "list", "--outdated", "--dev");
    is $app->exit_code, 0, "exit 0" or diag $app->stdout, $app->stderr;
    like $app->stderr, qr/^! --dev can't check for developer releases: the default index replaces public CPAN/m, "says --dev can't check" or diag $app->stderr;
    unlike $app->stdout, qr/1\.1_01/;
    like $app->stdout, qr/^Every dist in cpanfile\.snapshot is the latest release$/m;
};

done_testing;
