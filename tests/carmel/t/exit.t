use strict;
use Test::More;
use Bead::Test::CLI 'carmel';

subtest 'carmel install exit code' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'Plack', '999';
EOF

    $app->run_fails("install");
    is $app->exit_code, 1, "a failed install exits 1: Carmel's run catches the die";
};

subtest 'unknown command' => sub {
    my $app = cli();
    $app->run("bogus");
    is $app->exit_code, 255;
    like $app->stderr, qr/Can't find command 'bogus'/;
};

done_testing;

