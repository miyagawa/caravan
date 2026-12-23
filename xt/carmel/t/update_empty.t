use strict;
use Test::More;
use Copper::XT::CLI 'carmel';

subtest 'carmel update with empty cpanfile' => sub {
    my $app = cli();

    $app->write_cpanfile('');

    $app->run_ok("install");
    $app->run_ok("update");
};

done_testing;
