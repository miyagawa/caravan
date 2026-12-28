# caravan: requirements on core modules that aren't on CPAN by themselves (strict, UNIVERSAL)
# install nothing, list nothing, and caravan update succeeds. From Carmel's t/update_perl.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

subtest 'caravan install/update with non-dual core modules' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'strict';
requires 'UNIVERSAL';
EOF

    $app->run_ok("install");
    $app->run_ok("list");
    is $app->stdout, '';
    is scalar($app->snapshot->distributions), 0, "nothing in the snapshot";

    $app->run_ok("update");
    is scalar($app->snapshot->distributions), 0, "... after update either";
};

done_testing;
