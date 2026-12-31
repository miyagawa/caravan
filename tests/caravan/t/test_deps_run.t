# caravan: `caravan test-deps` runs the project's dependencies' test suites, each in a disposable copy
# of its artifact, never inside the artifact repository.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Path::Tiny ();


subtest 'caravan test-deps' => sub {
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
        # CARAVAN_LOG_DIR: the suites' logs there, in a directory of the run's own
        my $logs = Path::Tiny->tempdir;
        local $ENV{CARAVAN_LOG_DIR} = "$logs";
        $app->run_ok("test-deps", "Try::Tiny");
        my ($dir) = $app->stdout =~ /logs in (.+)$/m;
        like $dir, qr{^\Q$logs\E[/\\]test-deps-[\d.]+$}, "in CARAVAN_LOG_DIR";
        ok scalar(glob "$dir/Try-Tiny-*.log"), "the suite's log";
    }

    $app->run_ok("test-deps", "-q", "Try::Tiny");
    is $app->stdout, "", "-q: nothing when every suite passes";

    $app->run("test-deps", "No::Such::Module");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/no test suite for No::Such::Module/;
};

# a suite that goes quiet is stopped: caravan.toml's test-timeout, and --timeout over it
subtest 'the timeout' => sub {
    my $src = Path::Tiny->tempdir;
    my $dir = $src->child("Caravan-TestSlow-0.01");
    $dir->child("lib/Caravan")->mkpath; $dir->child("t")->mkpath;
    $dir->child("lib/Caravan/TestSlow.pm")->spew("package Caravan::TestSlow; our \$VERSION = '0.01'; 1;\n");
    $dir->child("t/slow.t")->spew("use Test::More tests => 1; sleep 3; ok 1;\n");
    $dir->child("Makefile.PL")->spew("use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Caravan::TestSlow', VERSION => '0.01');\n");
    system("tar", "czf", "$dir.tar.gz", "-C", "$src", "Caravan-TestSlow-0.01") == 0 or die;

    my $app = cli();
    $app->write_cpanfile("requires 'Caravan::TestSlow', url => 'file://$dir.tar.gz';\n");
    $app->write_file('caravan.toml', "[install]\ntest-timeout = 1\n");
    $app->run_ok("install");
    $app->run("test-deps");
    isnt $app->exit_code, 0, "caravan.toml's test-timeout stops it";
    like $app->stdout, qr/^Testing Caravan-TestSlow-0\.01 \.\.\. TIMEOUT /m or diag $app->stdout, $app->stderr;
    $app->run_ok("test-deps", "--timeout", "60");
    like $app->stdout, qr/^Testing Caravan-TestSlow-0\.01 \.\.\. OK/m, "--timeout wins";
    $app->run_ok("test-deps", "--timeout", "0");
    like $app->stdout, qr/^Testing Caravan-TestSlow-0\.01 \.\.\. OK/m, "--timeout 0 is no limit";
};

done_testing;
