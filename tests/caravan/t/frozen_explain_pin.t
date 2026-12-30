# caravan: --frozen explains a pinned module that didn't install by the release the snapshot
# pins, with no package indexes configured too (#10): not by CPAN's latest release, and
# not by the cooldown, which a pin doesn't go through
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;

my $caravan = Caravan::Test::caravan_bin();

# Caravan::Test::Pin needs Caravan::Test::Extra only when NEEDX is set, as a dist whose
# Makefile.PL adds a prerequisite on some machines only
my $makefile = sub {
    my $v = shift;
    qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Pin", VERSION => "$v", PREREQ_PM => { \$ENV{NEEDX} ? ("Caravan::Test::Extra" => 0) : () });\n};
};
my $web = Caravan::Test::Web->new;
$web->public_index;
$web->release('Caravan-Test-Extra', '1.0');
$web->release('Caravan-Test-Pin', '1.0', dynamic => 1, makefile => $makefile->('1.0'));
# public CPAN, as no mirror or index is configured (a cpanfile's mirror is an index)
local $ENV{CARAVAN_TEST_WEB} = $web->dir;

my $n = 0;
# each as a fresh CI runner: its own home and cache, so public CPAN's index is read again
my $frozen = sub {
    my($app, @args) = @_;
    $app->cmd("env", "CARAVAN_HOME=" . $app->dir->child(".state/home-" . ++$n), "CARAVAN_CACHE_DIR=" . $app->dir->child(".state/cache-$n"), "NEEDX=1", $caravan, "install", "--frozen", @args);
    isnt $app->exit_code, 0, "install --frozen fails";
    $app->stderr;
};

subtest 'CPAN has a newer release than the pin' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Test::Pin';\n");
    $app->run("install");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Pin-1\.0$/m, "pins 1.0";

    $web->release('Caravan-Test-Pin', '2.0', dynamic => 1, makefile => $makefile->('2.0'));
    my $err = $frozen->($app);
    like $err, qr/^error: Caravan::Test::Extra \(required by Caravan-Test-Pin-1\.0\) isn't in cpanfile\.snapshot, so it can't be installed with --frozen: /m, "says why" or diag $err;
    unlike $err, qr/2\.0/, "no word of the latest release" or diag $err;
    my @errors = $err =~ /^error: /mg;
    is scalar(@errors), 1, "one error" or diag $err;
};

subtest 'the pin is newer than the cooldown' => sub {
    my $fresh = Caravan::Test::Web->new;
    $fresh->public_index;
    $fresh->release('Caravan-Test-Extra', '1.0');
    $fresh->release('Caravan-Test-Pin', '1.0', dynamic => 1, makefile => $makefile->('1.0'));
    # uploaded 12 hours before CARAVAN_COOLDOWN_NOW (2026-01-02 12:00 UTC), by CHECKSUMS
    $fresh->release('Caravan-Test-Pin', '2.0', dynamic => 1, makefile => $makefile->('2.0'), undated => 1, checksums => '2026-01-01');
    local $ENV{CARAVAN_TEST_WEB} = $fresh->dir;
    local $ENV{CARAVAN_COOLDOWN_NOW} = 1767355200;
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::Test::Pin', '2.0';\n");
    $app->run("install");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Pin-2\.0$/m, "pins 2.0";

    my $err = $frozen->($app, "--cooldown", "1d");
    like $err, qr/^error: Caravan::Test::Extra \(required by Caravan-Test-Pin-2\.0\) isn't in cpanfile\.snapshot, so it can't be installed with --frozen: /m, "says why" or diag $err;
    unlike $err, qr/cooldown/, "no word of the cooldown" or diag $err;
    my @errors = $err =~ /^error: /mg;
    is scalar(@errors), 1, "one error" or diag $err;
};

done_testing;
