# caravan: `caravan run` and `caravan exec` load the project's version of a module and none of
# the modules it doesn't have. From Carmel's t/run.t (`carmel run`).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

subtest 'caravan run' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'Class::Tiny', '== 1.006';
EOF

    $app->run_ok("install");
    $app->run_ok("run", "-e", "use Class::Tiny; print Class::Tiny->VERSION");
    is $app->stdout, "1.006";
    $app->run_ok("run", "perl", "-e", "use Class::Tiny");

    $app->run_fails("run", "perl", "-e", "use Class::Tiny 1.008");
    like $app->stderr, qr/Class::Tiny version 1\.008 required--this is only version 1\.006/;
    $app->run_fails("run", "perl", "-e", "use Module::CPANfile");
    like $app->stderr, qr/Can't locate Module\/CPANfile\.pm/;

    $app->run_ok("exec", "perl", "-e", "use Class::Tiny");
    $app->run_fails("exec", "perl", "-e", "use Class::Tiny 1.008");
    like $app->stderr, qr/Class::Tiny version 1\.008 required--this is only version 1\.006/;
    $app->run_fails("exec", "perl", "-e", "use Module::CPANfile");
    like $app->stderr, qr/Can't locate Module\/CPANfile\.pm/;
};

done_testing;
