# bead: the cpanfile is perl code, and each evaluation starts a perl. `bead install`
# evaluates it once (perl selection and the install read the same evaluation); `bead exec`
# and `bead run` don't evaluate it while env.json is current for it (env.json records its
# `requires 'perl'`), and still notice when it changed; a pin is checked against that
# evaluation. Perl selection reads the cpanfile the command was given (`--cpanfile FILE`),
# not the root's.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
delete local $ENV{BEAD_PERL};

subtest "evaluated once by install, never by exec or run while env.json is current" => sub {
    my $app = cli(clean => 1);
    my $count = $app->dir->child("evaluations");
    my $counter = "BEGIN { open my \$fh, '>>', '$count' or die \$!; print \$fh qq{x\\n}; close \$fh }\n";
    $app->write_cpanfile("${counter}requires 'Try::Tiny';\n");
    my $evaluations = sub {
        my @args = @_;
        $count->remove;
        $app->cmd($bead, @args);
        is $app->exit_code, 0, "bead @args succeeds" or diag $app->stderr;
        $count->exists ? scalar(() = $count->slurp =~ /x/g) : 0;
    };
    is $evaluations->("install"), 1, "install evaluates the cpanfile once";
    is $evaluations->("install"), 1, "a hot install once too";
    is $evaluations->("exec", "perl", "-MTry::Tiny", "-e1"), 0, "exec doesn't evaluate it";
    is $evaluations->("run", "perl", "-MTry::Tiny", "-e1"), 0, "nor does run";
    is $evaluations->("exec", "--", "env"), 0, "nor exec's environment";

    $app->write_cpanfile("${counter}requires 'Try::Tiny';\n# changed\n");
    $evaluations->("exec", "true");
    like $app->stderr, qr/cpanfile has changed since the last `bead install`/, "a changed cpanfile still warns exec";
    $evaluations->("run", "true");
    like $app->stderr, qr/bead run: the cpanfile changed since the last install; installing the project first/, "and makes run install" or diag $app->stderr;
    is $evaluations->("exec", "true"), 0, "after which exec doesn't evaluate it again";

    # checking a pin against the cpanfile's requires 'perl' reads the install's evaluation
    $app->write_file(".perl-version", "system\n");
    is $evaluations->("install"), 1, "a pinned install evaluates it once too";
    is $evaluations->("exec", "true"), 0, "and exec on a pin doesn't";
    $app->dir->child(".perl-version")->remove;
};

subtest "--cpanfile FILE's requires 'perl' picks the perl" => sub {
    my $app = cli(clean => 1);
    # bead's "5.98": the perl running the tests, behind a wrapper with its own path
    my $managed = $app->dir->child(".state/bead-home/perls/5.98.0.1/bin");
    $managed->mkpath;
    $managed->child("perl")->spew("#!/bin/sh\nexec $^X \"\$@\"\n");
    chmod 0755, $managed->child("perl");

    $app->write_cpanfile("");
    $app->write_file("cpanfile.worker", "requires 'perl', '5.098';\n");
    $app->cmd($bead, "install", "--cpanfile", "cpanfile.worker");
    is $app->exit_code, 0, "install --cpanfile cpanfile.worker" or diag $app->stderr;
    like $app->stderr, qr{cpanfile requires perl 5\.098: using 5\.98\.0\.1}, "on the perl its requires 'perl' picks" or diag $app->stderr;
    $app->cmd($bead, "exec", "--cpanfile", "cpanfile.worker", "which", "perl");
    like $app->stdout, qr{perls/5\.98\.0\.1/bin/perl$}m, "and exec --cpanfile runs it" or diag $app->stderr;

    $app->cmd_ok($bead, "install");
    unlike $app->stderr, qr/requires perl/, "the root cpanfile has no requires 'perl': the PATH perl";
    $app->cmd($bead, "exec", "which", "perl");
    unlike $app->stdout, qr{perls/5\.98\.0\.1/}, "for exec too" or diag $app->stderr;

    # the other way around: the root's requirement isn't the worker's
    $app->write_cpanfile("requires 'perl', '5.999';\n");
    $app->write_file("cpanfile.worker", "");
    local $ENV{BEAD_NO_PERL_DOWNLOAD} = 1;
    $app->cmd($bead, "install", "--cpanfile", "cpanfile.worker");
    is $app->exit_code, 0, "the root's requires 'perl' doesn't stop the worker's install" or diag $app->stderr;
    unlike $app->stderr, qr/5\.999/, "nor is it mentioned";
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0, "the root's own install fails on it";
    like $app->stderr, qr/cpanfile requires perl 5\.999/, "naming it" or diag $app->stderr;
};

done_testing;
