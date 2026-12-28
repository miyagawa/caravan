# caravan: the cooldown in effect is checked when the command starts, before it does anything
# (PER-202): a bad CARAVAN_COOLDOWN fails `caravan install` even when nothing needs resolving, and
# `caravan add` before it edits the cpanfile. Only the value in effect counts: --cooldown
# overrides a bad CARAVAN_COOLDOWN, and either overrides a bad caravan.toml `cooldown`.
# No network: the cpanfiles need nothing or come from a stand-in CPAN (Caravan::Test::Web), and
# the module caravan add is given doesn't exist.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;


sub project {
    my $app = cli(clean => 1);
    $app->write_cpanfile("\n");
    $app;
}

subtest 'a bad CARAVAN_COOLDOWN fails at startup' => sub {
    my $app = project();
    {
        local $ENV{CARAVAN_COOLDOWN} = 'garbage';
        $app->run("install");
    }
    is $app->exit_code, 2, "caravan install, with nothing to resolve";
    is $app->stderr, "error: CARAVAN_COOLDOWN: bad cooldown 'garbage': use 7d, 12h, 30m or 90s\n", "says which setting, and the forms it takes";
    ok !$app->dir->child('cpanfile.snapshot')->exists, "before doing anything";

    {
        local $ENV{CARAVAN_COOLDOWN} = '9d';
        $app->run("install");
    }
    is $app->exit_code, 2, "longer than 7d";
    is $app->stderr, "error: CARAVAN_COOLDOWN: cooldown '9d' can't be more than 7d\n";

    {
        local $ENV{CARAVAN_COOLDOWN} = 'garbage';
        $app->run("add", "Caravan::Test::NoSuchModule");
    }
    is $app->exit_code, 2, "caravan add";
    like $app->stderr, qr/\Aerror: CARAVAN_COOLDOWN: bad cooldown 'garbage'/, "fails on the setting, before looking the module up";
    is $app->dir->child('cpanfile')->slurp, "\n", "the cpanfile isn't edited";
};

subtest 'only the cooldown in effect is checked' => sub {
    my $web = Caravan::Test::Web->new;
    $web->release('Caravan-Test-Dated', '1.0');
    local $ENV{CARAVAN_TEST_WEB} = $web->dir;
    my $app = project();
    $app->write_cpanfile("mirror '@{[ $web->mirror ]}';\nrequires 'Caravan::Test::Dated';\n");
    {
        local $ENV{CARAVAN_COOLDOWN} = 'garbage';
        $app->run("install", "--cooldown", "1d");
    }
    is $app->exit_code, 0, "--cooldown overrides a bad CARAVAN_COOLDOWN, with a release to check" or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Dated-1\.0$/m;

    $app->write_file("caravan.toml", "[install]\ncooldown = \"9d\"\n");
    $app->run("install");
    is $app->exit_code, 2, "a bad caravan.toml cooldown in effect";
    like $app->stderr, qr/caravan\.toml:2: install\.cooldown: cooldown '9d' can't be more than 7d/, "names the file and line";

    $app->run("install", "--cooldown", "1d");
    is $app->exit_code, 0, "--cooldown overrides it" or diag $app->stderr;
    $app->run("-q", "i", "--cooldown", "1d");
    is $app->exit_code, 0, "caravan -q i --cooldown 1d: i is install, with -q and --cooldown" or diag $app->stderr;
    {
        local $ENV{CARAVAN_COOLDOWN} = '1d';
        $app->run("install");
    }
    is $app->exit_code, 0, "CARAVAN_COOLDOWN overrides it" or diag $app->stderr;
    {
        local $ENV{CARAVAN_COOLDOWN} = '0';
        $app->run("install");
    }
    is $app->exit_code, 0, "CARAVAN_COOLDOWN=0 turns it off" or diag $app->stderr;
    {
        local $ENV{CARAVAN_COOLDOWN} = '';
        $app->run("install");
    }
    is $app->exit_code, 2, "CARAVAN_COOLDOWN= (empty) is unset: caravan.toml's is in effect";

    $app->run("exec", "--", $^X, "-e", "print qq{ran\\n}");
    is $app->exit_code, 0, "caravan exec, which installs nothing, doesn't check it" or diag $app->stderr;
    is $app->stdout, "ran\n";
};

subtest 'caravan remove takes --cooldown' => sub {
    my $app = project();
    $app->write_cpanfile("requires 'Caravan::Test::NoSuchModule';\n");
    $app->run("remove", "--cooldown", "1d", "Caravan::Test::NoSuchModule");
    is $app->exit_code, 0, "caravan remove --cooldown 1d" or diag $app->stdout, $app->stderr;
    unlike $app->dir->child('cpanfile')->slurp, qr/NoSuchModule/, "removes the module";
    $app->write_cpanfile("requires 'Caravan::Test::NoSuchModule';\n");
    $app->run("rm", "--cooldown", "1d", "Caravan::Test::NoSuchModule");
    is $app->exit_code, 0, "caravan rm --cooldown 1d too" or diag $app->stdout, $app->stderr;
    unlike $app->dir->child('cpanfile')->slurp, qr/NoSuchModule/;
};

done_testing;
