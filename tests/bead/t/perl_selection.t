# bead: choosing the perl. A cpanfile `requires 'perl'` no perl can meet fails before
# anything is resolved or written (and BEAD_NO_PERL_DOWNLOAD keeps it off the network);
# `bead perl X --help` only prints help; a pin or BEAD_PERL that names no perl is refused;
# a release wins over its release candidate; versions show as 5.34.1, not 5.034001.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use Path::Tiny;

my $bead = Bead::Test::bead_bin();
# no plenv or perlbrew perls but the ones a test makes
my $plenv = Path::Tiny->tempdir;
$plenv->child("versions")->mkpath;
local $ENV{PLENV_ROOT} = "$plenv";
local $ENV{PERLBREW_ROOT} = Path::Tiny->tempdir->stringify;
delete local $ENV{BEAD_PERL};
delete local $ENV{BEAD_NO_PERL_DOWNLOAD};

# a perl named VERSION: the perl running the tests, behind a wrapper with its own path
sub fake_perl {
    my $bin = shift->child("bin");
    $bin->mkpath;
    $bin->child("perl")->spew("#!/bin/sh\nexec $^X \"\$@\"\n");
    chmod 0755, $bin->child("perl");
}

subtest "requires 'perl' no perl meets, with BEAD_NO_PERL_DOWNLOAD" => sub {
    my $app = cli(clean => 1);
    # a dead mirror: nothing here may reach the network
    $app->write_cpanfile("mirror 'http://127.0.0.1:9/';\nrequires 'perl', '5.999';\nrequires 'Try::Tiny';\n");
    local $ENV{BEAD_NO_PERL_DOWNLOAD} = 1;
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0, "install fails";
    like $app->stderr, qr/cpanfile requires perl 5\.999, and no installed perl satisfies it \(considered: \d+\.\d+\.\d+ \(/, "naming the requirement and the perls considered, as 5.x.y" or diag $app->stderr;
    unlike $app->stderr, qr/\b5\.0\d{5}\b/, "no 5.034001-style version";
    like $app->stderr, qr/BEAD_NO_PERL_DOWNLOAD is set/, "and why nothing is downloaded";
    ok !$app->dir->child(".state/cache/perls-releases.json")->exists, "the prebuilt perl list isn't fetched";
    ok !$app->dir->child(".state/bead-home/perls")->exists, "no perl is installed";
    ok !$app->dir->child("cpanfile.snapshot")->exists, "no snapshot is written";
};

subtest "requires 'perl', '5.36': what it means, in the error" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror 'http://127.0.0.1:9/';\nrequires 'perl', '5.36';\n");
    local $ENV{BEAD_NO_PERL_DOWNLOAD} = 1;
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/cpanfile requires perl 5\.36 \(5\.36 is 5\.360 as a decimal version; for perl 5\.36 write 5\.036 or v5\.36\.0\), and no installed perl satisfies it/ or diag $app->stderr;
};

subtest "bead perl X --help prints help and does nothing else" => sub {
    my $app = cli(clean => 1);
    for my $args (["install", "--help"], ["install", "-h"], ["install", "5.40", "--help"], ["list", "--help"], ["pin", "--help"], ["pin", "5.40", "-h"], ["find", "--help"], ["uninstall", "--help"]) {
        $app->cmd($bead, "perl", @$args);
        is $app->exit_code, 0, "bead perl @$args succeeds" or diag $app->stderr;
        like $app->stdout, qr/^Usage: bead perl <command>/, "and prints the help";
    }
    ok !$app->dir->child(".state/bead-home/perls")->exists, "no perl is installed";
    ok !$app->dir->child(".state/cache/perls-releases.json")->exists, "nothing is fetched";
    ok !$app->dir->child(".perl-version")->exists, "nothing is pinned";
    $app->cmd($bead, "perl", "install", "--bogus");
    isnt $app->exit_code, 0, "an unknown option is refused";
    like $app->stderr, qr/unknown option --bogus/;
};

subtest "a pin or BEAD_PERL that names no perl is refused" => sub {
    my $app = cli(clean => 1);
    for my $bad ("abc", "6", "") {
        $app->cmd($bead, "perl", "pin", $bad);
        isnt $app->exit_code, 0, "bead perl pin '$bad' fails";
        like $app->stderr, qr/"\Q$bad\E" isn't a perl version/, "naming it" or diag $app->stderr;
    }
    ok !$app->dir->child(".perl-version")->exists, "nothing is pinned";

    # said as bead init --perl says it
    $app->cmd_ok($bead, "perl", "pin", "system");
    like $app->stderr, qr/\APinned perl system in \.perl-version$/m;
    $app->cmd_ok($bead, "perl", "pin", $^X);
    like $app->stderr, qr/\APinned perl \Q$^X\E in \.perl-version$/m, "a path once";
    $app->dir->child(".perl-version")->remove;

    $app->write_cpanfile("");
    $app->cmd_ok($bead, "install");
    for my $bad ("abc", "/bin/sh", "/nonexistent/perl") {
        local $ENV{BEAD_PERL} = $bad;
        for my $cmd (["perl", "find"], ["exec", "perl", "-e", "print qq{ran\\n}"], ["install"]) {
            $app->cmd($bead, @$cmd);
            isnt $app->exit_code, 0, "BEAD_PERL=$bad: bead @$cmd[0,1] fails";
            like $app->stderr, qr/BEAD_PERL=\Q$bad\E: /, "naming it" or diag $app->stderr;
            unlike $app->stdout, qr/^ran$/m, "and runs nothing";
        }
    }
    {
        local $ENV{BEAD_PERL} = "system";
        $app->cmd($bead, "exec", "perl", "-e", "print qq{ran\\n}");
        like $app->stdout, qr/^ran$/m, "BEAD_PERL=system still works" or diag $app->stderr;
    }
    $app->write_file(".perl-version", "abc\n");
    $app->cmd($bead, "exec", "perl", "-e", "print qq{ran\\n}");
    isnt $app->exit_code, 0, "a .perl-version naming no perl fails exec";
    like $app->stderr, qr/the perl pinned in \S+\.perl-version: "abc" isn't a perl version/, "naming the file and the value" or diag $app->stderr;
};

subtest "a release wins over its release candidate" => sub {
    my $app = cli(clean => 1);
    fake_perl($plenv->child("versions/$_")) for "5.98.0", "5.98.0-RC2";
    $app->write_cpanfile("requires 'perl', '== 5.98.0';\n");
    $app->run_ok("install");
    like $app->stderr, qr{cpanfile requires perl == v?5\.98\.0: using 5\.98\.0 \(}, "the release" or diag $app->stderr;
    unlike $app->stderr, qr/RC2/, "not the release candidate";
    $app->cmd($bead, "perl", "find", "5.98");
    like $app->stdout, qr{versions/5\.98\.0/bin/perl$}m, "bead perl find 5.98 too" or diag $app->stderr;
    $app->cmd($bead, "perl", "find", "5.98.0-RC2");
    like $app->stdout, qr{versions/5\.98\.0-RC2/bin/perl$}m, "the candidate only by its name" or diag $app->stderr;
    $plenv->child("versions/$_")->remove_tree for "5.98.0", "5.98.0-RC2";
};

done_testing;
