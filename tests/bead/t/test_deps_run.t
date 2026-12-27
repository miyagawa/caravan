# bead: `bead test-deps` runs the resolved set's test suites, each in a disposable copy
# of its artifact, never inside the artifact repository. The carmel front end has no
# test-deps, as Carmel.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();

subtest 'bead test-deps' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");

    $app->cmd_ok($bead, "install");
    $app->cmd_ok($bead, "test-deps", "Try::Tiny");
    like $app->stdout, qr/Testing Try-Tiny-\S+ \.\.\. OK/;
    like $app->stdout, qr/^All 1 passed$/m;

    my ($logdir) = $app->stdout =~ /logs in (\S+)/;
    ok -d $logdir, "log dir";
    ok !grep(-d, glob "$logdir/*"), "workspaces of passing suites are removed";

    $app->cmd($bead, "test-deps", "No::Such::Module");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/no test suite for No::Such::Module/;
};

subtest 'carmel test-deps is an unknown command, as in Carmel' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->cmd($bead, "carmel", "test-deps");
    isnt $app->exit_code, 0;
    is $app->stderr, "Can't find command 'test-deps': run `carmel help` to see the list of commands.\n";
    $app->cmd_ok($bead, "carmel", "help");
    unlike $app->stdout, qr/test-deps/, "carmel help doesn't list it";
};

done_testing;
