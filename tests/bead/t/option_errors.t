# bead: a mistyped option or command is refused, with the one it most likely meant, before
# anything changes; two options that name different cpanfile sections are an error
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();

subtest 'add, remove and update' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    my %usage = (add => "bead add [OPTIONS] <MODULE>...", remove => "bead remove [OPTIONS] <MODULE>...", update => "bead update [OPTIONS] [MODULE]...");
    for my $cmd ([qw(add --tset Foo)], [qw(remove --tset Try::Tiny)], [qw(update --tset)]) {
        $app->cmd($bead, @$cmd);
        is $app->exit_code, 2, "@$cmd fails as a usage error";
        is $app->stderr, "error: unexpected argument '--tset' found\n\n  tip: a similar argument exists: '--test'\n\nUsage: $usage{$cmd->[0]}\n\nFor more information, try '--help'.\n", "@$cmd: clap's form, with the guess";
    }
    $app->cmd($bead, "add", "--frobnicate", "Foo");
    is $app->stderr, "error: unexpected argument '--frobnicate' found\n\nUsage: bead add [OPTIONS] <MODULE>...\n\nFor more information, try '--help'.\n", "no guess for what's near nothing";
    $app->cmd($bead, "update", "--refernce");
    like $app->stderr, qr/^error: unexpected argument '--refernce' found\n\nUsage: /, "update takes no --ref";
    is $app->dir->child('cpanfile')->slurp, "requires 'Try::Tiny';\n", "the cpanfile is unchanged";
    $app->cmd($bead, "diff", "--no-chnages");
    is $app->exit_code, 2, "bead diff too";
    like $app->stderr, qr/^error: unexpected argument '--no-chnages' found\n\n  tip: a similar argument exists: '--no-changes'\n\nUsage: bead diff /;
    $app->cmd($bead, "test-deps", "--jbos", "2");
    is $app->exit_code, 2, "bead test-deps too";
    like $app->stderr, qr/^error: unexpected argument '--jbos' found\n\n  tip: a similar argument exists: '--jobs'\n\nUsage: bead test-deps /;
};

subtest "missing and bad values" => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->cmd($bead, "add", "Foo", "--phase");
    is $app->exit_code, 2, "--phase with no value";
    is $app->stderr, "error: a value is required for '--phase <NAME>' but none was supplied\n\nFor more information, try '--help'.\n";
    $app->cmd($bead, "add", "--phase", "bogus", "Foo");
    is $app->exit_code, 2, "a --phase that's no section";
    like $app->stderr, qr/^error: invalid value 'bogus' for '--phase <NAME>': it's runtime, test, develop, build or configure\n/;
    is $app->dir->child('cpanfile')->slurp, "requires 'Try::Tiny';\n", "the cpanfile is unchanged";
};

subtest "the carmel front end has Carmel's commands and options only" => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    for my $cmd (qw(bundle vendor)) {
        $app->cmd($bead, "carmel", $cmd);
        is $app->exit_code, 255, "carmel $cmd";
        is $app->stderr, "Can't find command '$cmd': run `carmel help` to see the list of commands.\n";
    }
    ok !$app->dir->child('vendor')->exists, "nothing packaged";
    $app->cmd($bead, "carmel", "install", "--deployment");
    is $app->exit_code, 1, "carmel install --deployment fails as Carmel's cmd_install does";
    is $app->stderr, "Usage: carmel install\n";
};

subtest "help after bead run's options" => sub {
    my $app = cli();
    for my $args (["-q", "run", "--help"], ["run", "-v", "--help"]) {
        $app->cmd($bead, @$args);
        is $app->exit_code, 0, "bead @$args";
        like $app->stdout, qr/^Usage: bead run /m, "... prints bead run's help" or diag $app->stderr;
    }
};

subtest "clap's errors show the command's usage" => sub {
    my $app = cli();
    $app->cmd($bead, "install", "--frozne");
    is $app->exit_code, 2;
    like $app->stderr, qr/^error: unexpected argument '--frozne' found\n\n  tip: a similar argument exists: '--frozen'\n\nUsage: bead install \[OPTIONS\]\n/, "not the mistyped option's neighbour" or diag $app->stderr;
};

subtest 'two sections' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->cmd($bead, "add", "--test", "--develop", "Foo");
    isnt $app->exit_code, 0;
    is $app->stderr, "error: --test and --develop name two sections: give one\n";
    $app->cmd($bead, "add", "--phase=build", "--configure", "Foo");
    is $app->stderr, "error: --phase and --configure name two sections: give one\n";
    is $app->dir->child('cpanfile')->slurp, "requires 'Try::Tiny';\n", "the cpanfile is unchanged";
};

subtest 'bead perl' => sub {
    my $app = cli();
    $app->cmd($bead, "perl", "lsit");
    is $app->exit_code, 2;
    is $app->stderr, "error: unrecognized subcommand 'lsit'\n\n  tip: a similar subcommand exists: 'list'\n\nUsage: bead perl [COMMAND]\n\nFor more information, try '--help'.\n";
    $app->cmd($bead, "perl", "list", "--avialable");
    is $app->exit_code, 2;
    is $app->stderr, "error: unexpected argument '--avialable' found\n\n  tip: a similar argument exists: '--available'\n\nUsage: bead perl list [OPTIONS]\n\nFor more information, try '--help'.\n";
};

subtest 'commands' => sub {
    my $app = cli();
    $app->cmd($bead, "isntall");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/unrecognized subcommand 'isntall'.*'install'/s, "clap's tip";
};

subtest 'the index options in every form clap takes' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    my $idx = $app->dir->child("no-such-index");
    for my $form (["-i$idx"], ["-i", "$idx"], ["-i=$idx"], ["--index", "$idx"], ["--index=$idx"], ["--default-index", "$idx"], ["--default-index=$idx"]) {
        $app->cmd($bead, "install", @$form);
        is $app->exit_code, 1, "install @$form fails";
        like $app->stderr, qr/the index file:\S*no-such-index can't be read/, "on that index: @$form is used";
    }
    # -i in a cluster isn't taken out before clap parses: refused, never ignored
    $app->cmd($bead, "install", "-vi", "$idx");
    is $app->exit_code, 2, "install -vi URL is a usage error";
    like $app->stderr, qr/^error: give -i as an argument of its own/, "and says how to give it";
    $app->cmd($bead, "lib", "install", "-qi", "$idx", "Foo");
    is $app->exit_code, 2, "lib install -qi URL too";
};

done_testing;
