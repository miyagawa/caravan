# bead: `carmel test-deps` runs the resolved set's test suites, each in a disposable
# copy of its artifact, never inside the artifact repository.
use strict;
use Test::More;
use Bead::Test::CLI 'carmel';

subtest 'carmel test-deps' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'Try::Tiny';
EOF

    $app->run_ok("install");
    $app->run_ok("test-deps", "Try::Tiny");
    like $app->stdout, qr/Testing Try-Tiny-\S+ \.\.\. OK/;
    like $app->stdout, qr/All 1 distributions passed/;

    my ($logdir) = $app->stdout =~ /logs in (\S+)/;
    ok -d $logdir, "log dir";
    ok !grep(-d, glob "$logdir/*"), "workspaces of passing suites are removed";

    $app->run_ok("test-deps", "No::Such::Module");
    like $app->stdout, qr/No test suites to run/;
};

done_testing;
