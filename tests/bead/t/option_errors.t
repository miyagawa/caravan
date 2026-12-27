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
    my %usage = (add => "bead add [OPTIONS] MODULE...", remove => "bead remove MODULE...", update => "bead update [OPTIONS] [MODULE...]");
    for my $cmd ([qw(add --tset Foo)], [qw(remove --tset Try::Tiny)], [qw(update --tset)]) {
        $app->cmd($bead, @$cmd);
        is $app->exit_code, 2, "@$cmd fails as a usage error";
        is $app->stderr, "error: unexpected argument '--tset' found\n\n  tip: a similar argument exists: '--test'\n\nUsage: $usage{$cmd->[0]}\n\nFor more information, try '--help'.\n", "@$cmd: clap's form, with the guess";
    }
    $app->cmd($bead, "add", "--frobnicate", "Foo");
    is $app->stderr, "error: unexpected argument '--frobnicate' found\n\nUsage: bead add [OPTIONS] MODULE...\n\nFor more information, try '--help'.\n", "no guess for what's near nothing";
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
    is $app->stderr, "error: unrecognized subcommand 'lsit'\n\n  tip: a similar subcommand exists: 'list'\n\nUsage: bead perl <command>\n\nFor more information, try '--help'.\n";
    $app->cmd($bead, "perl", "list", "--avialable");
    is $app->exit_code, 2;
    is $app->stderr, "error: unexpected argument '--avialable' found\n\n  tip: a similar argument exists: '--available'\n\nUsage: bead perl list [--available]\n\nFor more information, try '--help'.\n";
};

subtest 'commands' => sub {
    my $app = cli();
    $app->cmd($bead, "isntall");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/unrecognized subcommand 'isntall'.*'install'/s, "clap's tip";
};

done_testing;
