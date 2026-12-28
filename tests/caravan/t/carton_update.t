# caravan: `caravan update` refuses a module the project doesn't have and a version the cpanfile
# rules out, leaving the snapshot as it was; takes a dist up to the newest version the
# cpanfile allows; and with no arguments takes it down to a cpanfile's lower pin. Ported
# from Carton xt/cli/update.t (`carton check` is `caravan install --frozen`).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

sub try_tiny {
    my $app = shift;
    my $dist = $app->snapshot->find('Try::Tiny');
    $dist && $dist->name;
}

sub loads {
    my($app, $version, $what) = @_;
    local $Test::Builder::Level = $Test::Builder::Level + 1;
    $app->run("exec", "perl", "-MTry::Tiny", "-e", 'print Try::Tiny->VERSION');
    is $app->stdout, $version, $what or diag $app->stderr;
}

subtest 'caravan update NonExistentModule' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny', '== 0.09';\n");
    $app->run_ok("install");
    $app->run("update", "XYZ");
    isnt $app->exit_code, 0, "update fails";
    is $app->stderr, "error: XYZ is not found in cpanfile or cpanfile.snapshot\n", "naming the module";
    is try_tiny($app), 'Try-Tiny-0.09', "nothing updated";
};

subtest 'caravan update Module@version the cpanfile rules out' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny', '== 0.09';\n");
    $app->run_ok("install");
    $app->run("update", 'Try::Tiny@0.12');
    isnt $app->exit_code, 0, "update fails";
    like $app->stderr, qr/^error: requested version for Try::Tiny '== 0\.12' conflicts with version required in cpanfile '== 0\.09'/m, "naming the module and both versions";
    $app->run_ok("list");
    is $app->stdout, "Try::Tiny (0.09)\n", "nothing updated";
    is try_tiny($app), 'Try-Tiny-0.09', "... in the snapshot";
    loads($app, "0.09", "... or what exec loads");
};

subtest 'caravan update upgrades a dist' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny', '== 0.09';\n");
    $app->run_ok("install");
    $app->run_ok("list");
    is $app->stdout, "Try::Tiny (0.09)\n";

    $app->write_cpanfile("requires 'Try::Tiny', '>= 0.09, <= 0.12';\n");
    $app->run_ok("install");
    $app->run_ok("install", "--frozen");
    $app->run_ok("list");
    is $app->stdout, "Try::Tiny (0.09)\n", "install keeps the version that still fits";

    $app->run_ok("update", "Try::Tiny");
    like $app->stderr, qr/^ ~ Try-Tiny 0\.09 -> 0\.12$/m, "update says what changed";
    $app->run_ok("install", "--frozen");
    $app->run_ok("list");
    is $app->stdout, "Try::Tiny (0.12)\n";
    is try_tiny($app), 'Try-Tiny-0.12', "the snapshot has Try-Tiny-0.12";
    loads($app, "0.12", "exec loads Try::Tiny 0.12");
};

subtest 'downgrade a distribution' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny', '0.16';\n");
    $app->run_ok("install");
    $app->run_ok("list");
    like $app->stdout, qr/^Try::Tiny \(0\.\d\d\)$/m;

    $app->write_cpanfile("requires 'Try::Tiny', '== 0.09';\n");
    $app->run_ok("update");
    $app->run_ok("list");
    is $app->stdout, "Try::Tiny (0.09)\n";
    is try_tiny($app), 'Try-Tiny-0.09', "the snapshot has Try-Tiny-0.09";
    loads($app, "0.09", "exec loads Try::Tiny 0.09");

    # a TODO in Carton ('collecting wrong install info'): the main CLI keeps 0.09
    $app->write_cpanfile("requires 'Try::Tiny', '0.09';\n");
    $app->run_ok("install");
    $app->run_ok("list");
    is $app->stdout, "Try::Tiny (0.09)\n", "a looser requirement keeps 0.09";
    is try_tiny($app), 'Try-Tiny-0.09';
};

done_testing;
