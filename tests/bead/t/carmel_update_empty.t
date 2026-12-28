# bead: bead install and bead update succeed with an empty cpanfile, leaving an empty
# snapshot. From Carmel's t/update_empty.t.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';

subtest 'bead update with empty cpanfile' => sub {
    my $app = cli();

    $app->write_cpanfile('');

    $app->run_ok("install");
    $app->run_ok("update");
    is scalar($app->snapshot->distributions), 0, "an empty snapshot";
    $app->run_ok("list");
    is $app->stdout, '';
};

done_testing;
