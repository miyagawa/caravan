# caravan: a mistyped option or command is refused, with the one it most likely meant, before
# anything changes; two options that name different cpanfile sections are an error
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';


subtest 'add, remove and update' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    my %usage = (add => "caravan add [OPTIONS] <MODULE>...", remove => "caravan remove [OPTIONS] <MODULE>...", update => "caravan update [OPTIONS] [MODULE]...");
    for my $cmd ([qw(add --tset Foo)], [qw(remove --tset Try::Tiny)], [qw(update --tset)]) {
        $app->run(@$cmd);
        is $app->exit_code, 2, "@$cmd fails as a usage error";
        # --test is caravan add's alone (the cpanfile's test section)
        my $tip = $cmd->[0] eq 'add' ? "  tip: a similar argument exists: '--test'\n\n" : "";
        is $app->stderr, "error: unexpected argument '--tset' found\n\n${tip}Usage: $usage{$cmd->[0]}\n\nFor more information, try '--help'.\n", "@$cmd: clap's form, with the guess";
    }
    $app->run("add", "--frobnicate", "Foo");
    is $app->stderr, "error: unexpected argument '--frobnicate' found\n\nUsage: caravan add [OPTIONS] <MODULE>...\n\nFor more information, try '--help'.\n", "no guess for what's near nothing";
    $app->run("update", "--refernce");
    like $app->stderr, qr/^error: unexpected argument '--refernce' found\n\nUsage: /, "update takes no --ref";
    is $app->dir->child('cpanfile')->slurp, "requires 'Try::Tiny';\n", "the cpanfile is unchanged";
    $app->run("diff", "--no-chnages");
    is $app->exit_code, 2, "caravan diff too";
    like $app->stderr, qr/^error: unexpected argument '--no-chnages' found\n\n  tip: a similar argument exists: '--no-changes'\n\nUsage: caravan diff /;
    $app->run("test-deps", "--jbos", "2");
    is $app->exit_code, 2, "caravan test-deps too";
    like $app->stderr, qr/^error: unexpected argument '--jbos' found\n\n  tip: a similar argument exists: '--jobs'\n\nUsage: caravan test-deps /;
};

subtest "missing and bad values" => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->run("add", "Foo", "--phase");
    is $app->exit_code, 2, "--phase with no value";
    is $app->stderr, "error: a value is required for '--phase <NAME>' but none was supplied\n\nFor more information, try '--help'.\n";
    $app->run("add", "--phase", "bogus", "Foo");
    is $app->exit_code, 2, "a --phase that's no section";
    like $app->stderr, qr/^error: invalid value 'bogus' for '--phase <NAME>': it's runtime, test, develop, build or configure\n/;
    is $app->dir->child('cpanfile')->slurp, "requires 'Try::Tiny';\n", "the cpanfile is unchanged";
};

subtest "help after caravan run's options" => sub {
    my $app = cli();
    for my $args (["-q", "run", "--help"], ["run", "-v", "--help"]) {
        $app->run(@$args);
        is $app->exit_code, 0, "caravan @$args";
        like $app->stdout, qr/^Usage: caravan run /m, "... prints caravan run's help" or diag $app->stderr;
    }
};

subtest "clap's errors show the command's usage" => sub {
    my $app = cli();
    $app->run("install", "--frozne");
    is $app->exit_code, 2;
    like $app->stderr, qr/^error: unexpected argument '--frozne' found\n\n  tip: a similar argument exists: '--frozen'\n\nUsage: caravan install \[OPTIONS\]\n/, "not the mistyped option's neighbour" or diag $app->stderr;
};

subtest 'two sections' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->run("add", "--test", "--develop", "Foo");
    isnt $app->exit_code, 0;
    is $app->stderr, "error: --test and --develop name two sections: give one\n";
    $app->run("add", "--phase=build", "--configure", "Foo");
    is $app->stderr, "error: --phase and --configure name two sections: give one\n";
    is $app->dir->child('cpanfile')->slurp, "requires 'Try::Tiny';\n", "the cpanfile is unchanged";
};

subtest 'caravan perl' => sub {
    my $app = cli();
    $app->run("perl", "lsit");
    is $app->exit_code, 2;
    is $app->stderr, "error: unrecognized subcommand 'lsit'\n\n  tip: a similar subcommand exists: 'list'\n\nUsage: caravan perl [COMMAND]\n\nFor more information, try '--help'.\n";
    $app->run("perl", "list", "--avialable");
    is $app->exit_code, 2;
    is $app->stderr, "error: unexpected argument '--avialable' found\n\n  tip: a similar argument exists: '--available'\n\nUsage: caravan perl list [OPTIONS]\n\nFor more information, try '--help'.\n";
};

subtest 'commands' => sub {
    my $app = cli();
    $app->run("isntall");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/unrecognized subcommand 'isntall'.*'install'/s, "clap's tip";
};

subtest 'the index options in every form clap takes' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    my $idx = $app->dir->child("no-such-index");
    for my $form (["-i$idx"], ["-i", "$idx"], ["-i=$idx"], ["--index", "$idx"], ["--index=$idx"], ["--default-index", "$idx"], ["--default-index=$idx"]) {
        $app->run("install", @$form);
        is $app->exit_code, 1, "install @$form fails";
        like $app->stderr, qr/the index file:\S*no-such-index can't be read/, "on that index: @$form is used";
    }
    # -i in a cluster isn't taken out before clap parses: refused, never ignored
    $app->run("install", "-vi", "$idx");
    is $app->exit_code, 2, "install -vi URL is a usage error";
    like $app->stderr, qr/^error: give -i as an argument of its own/, "and says how to give it";
    $app->run("lib", "install", "-qi", "$idx", "Foo");
    is $app->exit_code, 2, "lib install -qi URL too";
};

done_testing;
