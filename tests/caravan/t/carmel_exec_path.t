# caravan: `caravan exec` puts the scripts of the project's builds on PATH, ahead of the
# shell's. From Carmel's t/exec_path.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

subtest 'caravan exec overwrites ENV' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'App::Ack';
EOF

    $app->run_ok("install");
    $app->run_ok("exec", "which", "ack");
    like $app->stdout, qr!ack-.*/blib/script/ack! or diag $app->stderr;
};

done_testing;
