use strict;
use Test::More;
use Copper::XT::CLI 'carmel';

subtest 'sub dependencies clobbers root requirements' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'Cookie::Baker';
requires 'URI';
EOF

    $app->run_ok("install");

    $app->run_ok("show", "URI");
    unlike $app->stderr, qr/Can't find a module named 'URI'/;
};

done_testing;
