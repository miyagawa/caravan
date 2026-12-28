# bead: `bead exec CMD -h` passes -h to CMD, not to bead. From Carmel's t/exec_h.t.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';

subtest 'bead exec cmd -h' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'Module::CPANfile';
EOF

    $app->run_ok("install");
    $app->run_fails("exec", "cpanfile-dump", "-h"); # cpanfile-dump -h exits with non-zero

    like $app->stdout, qr/Usage:.*cpanfile-dump/s or diag $app->stderr;
    unlike $app->stdout . $app->stderr, qr/bead exec|project's perl and modules/, "not bead's help";
};

done_testing;
