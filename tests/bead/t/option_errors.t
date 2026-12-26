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
    for my $cmd ([qw(add --tset Foo)], [qw(remove --tset Try::Tiny)], [qw(update --tset)]) {
        $app->cmd($bead, @$cmd);
        isnt $app->exit_code, 0, "@$cmd fails";
        is $app->stderr, "error: Unknown option: --tset (did you mean --test?)\nRun `bead $cmd->[0] --help` for the options.\n", "@$cmd: the guess";
    }
    $app->cmd($bead, "add", "--frobnicate", "Foo");
    is $app->stderr, "error: Unknown option: --frobnicate\nRun `bead add --help` for the options.\n", "no guess for what's near nothing";
    $app->cmd($bead, "update", "--refernce");
    like $app->stderr, qr/^error: Unknown option: --refernce\n/, "update takes no --ref";
    is $app->dir->child('cpanfile')->slurp, "requires 'Try::Tiny';\n", "the cpanfile is unchanged";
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
    isnt $app->exit_code, 0;
    like $app->stderr, qr/unknown command: bead perl lsit \(did you mean bead perl list\? try bead perl help\)/;
    $app->cmd($bead, "perl", "list", "--avialable");
    like $app->stderr, qr/unknown option --avialable for bead perl list \(did you mean --available\?/;
};

subtest 'commands' => sub {
    my $app = cli();
    $app->cmd($bead, "isntall");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/unrecognized subcommand 'isntall'.*'install'/s, "clap's tip";
};

done_testing;
