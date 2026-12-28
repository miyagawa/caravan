# bead: `bead test-deps` runs the resolved set's test suites, each in a disposable copy
# of its artifact, never inside the artifact repository.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';


subtest 'bead test-deps' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");

    $app->run_ok("install");
    $app->run_ok("test-deps", "Try::Tiny");
    like $app->stdout, qr/Testing Try-Tiny-\S+ \.\.\. OK/;
    like $app->stdout, qr/^All 1 passed$/m;

    my ($logdir) = $app->stdout =~ /logs in (\S+)/;
    ok -d $logdir, "log dir";
    ok !grep(-d, glob "$logdir/*"), "workspaces of passing suites are removed";

    $app->run_ok("test-deps", "-q", "Try::Tiny");
    is $app->stdout, "", "-q: nothing when every suite passes";

    $app->run("test-deps", "No::Such::Module");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/no test suite for No::Such::Module/;
};

done_testing;
