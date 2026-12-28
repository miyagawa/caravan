# caravan: `requires 'Foo', '== 1.0'` installs exactly that release: the snapshot, caravan
# list and caravan exec show it. From Carmel's t/exact.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

subtest 'caravan install with exact' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'Try::Tiny', '== 0.22';
EOF

    $app->run_ok("install");
    is $app->snapshot->find("Try::Tiny")->name, "Try-Tiny-0.22", "the snapshot pins Try-Tiny-0.22";

    $app->run_ok("list");
    like $app->stdout, qr/^Try::Tiny \(0\.22\)$/m or diag $app->stderr;

    $app->run_ok("exec", "perl", "-MTry::Tiny", "-e", 'print Try::Tiny->VERSION');
    is $app->stdout, "0.22", "exec loads Try::Tiny 0.22";
};

done_testing;
