# bead: `bead test-deps` runs the resolved set's test suites, each in a disposable copy
# of its artifact, never inside the artifact repository.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Path::Tiny ();


subtest 'bead test-deps' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");

    $app->run_ok("install");
    $app->run_ok("test-deps", "Try::Tiny");
    like $app->stdout, qr/Testing Try-Tiny-\S+ \.\.\. OK/;
    like $app->stdout, qr/^All 1 passed$/m;

    my ($logdir) = $app->stdout =~ /logs in (.+)$/m;
    ok -d $logdir, "log dir";
    ok !grep(-d, glob "$logdir/*"), "workspaces of passing suites are removed";

    {
        # BEAD_LOG_DIR: the suites' logs there, in a directory of the run's own
        my $logs = Path::Tiny->tempdir;
        local $ENV{BEAD_LOG_DIR} = "$logs";
        $app->run_ok("test-deps", "Try::Tiny");
        my ($dir) = $app->stdout =~ /logs in (.+)$/m;
        like $dir, qr{^\Q$logs\E[/\\]test-deps-[\d.]+$}, "in BEAD_LOG_DIR";
        ok scalar(glob "$dir/Try-Tiny-*.log"), "the suite's log";
    }

    $app->run_ok("test-deps", "-q", "Try::Tiny");
    is $app->stdout, "", "-q: nothing when every suite passes";

    $app->run("test-deps", "No::Such::Module");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/no test suite for No::Such::Module/;
};

done_testing;
