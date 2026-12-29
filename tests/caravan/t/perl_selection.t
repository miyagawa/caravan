# caravan: choosing the perl. A cpanfile `requires 'perl'` no perl can meet fails before
# anything is resolved or written (and CARAVAN_NO_PERL_DOWNLOAD keeps it off the network);
# `caravan perl X --help` only prints help; a pin or CARAVAN_PERL that names no perl is refused;
# a release wins over its release candidate; versions show as 5.34.1, not 5.034001.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Path::Tiny;
use JSON::PP ();

my $caravan = Caravan::Test::caravan_bin();
# no plenv or perlbrew perls but the ones a test makes
my $plenv = Path::Tiny->tempdir;
$plenv->child("versions")->mkpath;
local $ENV{PLENV_ROOT} = "$plenv";
local $ENV{PERLBREW_ROOT} = Path::Tiny->tempdir->stringify;
delete local $ENV{CARAVAN_PERL};
delete local $ENV{CARAVAN_NO_PERL_DOWNLOAD};

# a perl named VERSION: the perl running the tests, behind a wrapper with its own path
sub fake_perl {
    my $bin = shift->child("bin");
    $bin->mkpath;
    $bin->child("perl")->spew("#!/bin/sh\nexec $^X \"\$@\"\n");
    chmod 0755, $bin->child("perl");
}

subtest "requires 'perl' no perl meets, with CARAVAN_NO_PERL_DOWNLOAD" => sub {
    my $app = cli(clean => 1);
    # a dead mirror: nothing here may reach the network
    $app->write_cpanfile("mirror 'http://127.0.0.1:9/';\nrequires 'perl', '5.999';\nrequires 'Try::Tiny';\n");
    local $ENV{CARAVAN_NO_PERL_DOWNLOAD} = 1;
    $app->run("install");
    isnt $app->exit_code, 0, "install fails";
    like $app->stderr, qr/cpanfile requires perl 5\.999, and no installed perl satisfies it \(considered: \d+\.\d+\.\d+ \(/, "naming the requirement and the perls considered, as 5.x.y" or diag $app->stderr;
    unlike $app->stderr, qr/\b5\.0\d{5}\b/, "no 5.034001-style version";
    like $app->stderr, qr/CARAVAN_NO_PERL_DOWNLOAD is set/, "and why nothing is downloaded";
    ok !$app->dir->child(".state/cache/perls-releases.json")->exists, "the prebuilt perl list isn't fetched";
    ok !$app->dir->child(".state/caravan-home/perls")->exists, "no perl is installed";
    ok !$app->dir->child("cpanfile.snapshot")->exists, "no snapshot is written";
    unlike $app->stderr, qr/Try-Tiny|^ \+ /m, "and nothing is installed";
};

subtest "requires 'perl', '5.36': what it means, in the error" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror 'http://127.0.0.1:9/';\nrequires 'perl', '5.36';\n");
    local $ENV{CARAVAN_NO_PERL_DOWNLOAD} = 1;
    $app->run("install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/cpanfile requires perl 5\.36 \(5\.36 is 5\.360 as a decimal version; for perl 5\.36 write 5\.036 or v5\.36\.0\), and no installed perl satisfies it/ or diag $app->stderr;
};

subtest "caravan perl X --help prints help and does nothing else" => sub {
    my $app = cli(clean => 1);
    for my $args (["install", "--help"], ["install", "-h"], ["install", "5.40", "--help"], ["list", "--help"], ["pin", "--help"], ["pin", "5.40", "-h"], ["find", "--help"], ["uninstall", "--help"]) {
        $app->run("perl", @$args);
        is $app->exit_code, 0, "caravan perl @$args succeeds" or diag $app->stderr;
        like $app->stdout, qr/^Usage: caravan perl \Q$args->[0]\E\b/m, "and prints that command's help";
    }
    $app->run_ok("help", "perl", "install");
    like $app->stdout, qr/^Usage: caravan perl install \[OPTIONS\] \[VERSION\]$/m, "caravan help perl install too";
    $app->run_ok("perl", "--help");
    like $app->stdout, qr/^Usage: caravan perl \[COMMAND\]$/m, "caravan perl --help lists the commands";
    like $app->stdout, qr/^  install +Download a ready-to-use perl/m;
    ok !$app->dir->child(".state/caravan-home/perls")->exists, "no perl is installed";
    ok !$app->dir->child(".state/cache/perls-releases.json")->exists, "nothing is fetched";
    ok !$app->dir->child(".perl-version")->exists, "nothing is pinned";
    $app->run("perl", "install", "--bogus");
    isnt $app->exit_code, 0, "an unknown option is refused";
    like $app->stderr, qr/unexpected argument '--bogus' found/;
};

subtest "a pin or CARAVAN_PERL that names no perl is refused" => sub {
    my $app = cli(clean => 1);
    for my $bad ("abc", "6", "") {
        $app->run("perl", "pin", $bad);
        isnt $app->exit_code, 0, "caravan perl pin '$bad' fails";
        like $app->stderr, qr/"\Q$bad\E" isn't a perl version/, "naming it" or diag $app->stderr;
    }
    ok !$app->dir->child(".perl-version")->exists, "nothing is pinned";

    # said as caravan init --perl says it
    $app->run_ok("perl", "pin", "system");
    like $app->stderr, qr/\APinned perl system in \.perl-version$/m;
    $app->run_ok("perl", "pin", $^X);
    like $app->stderr, qr/\APinned perl \Q$^X\E in \.perl-version$/m, "a path once";
    $app->dir->child(".perl-version")->remove;

    $app->write_cpanfile("");
    $app->run_ok("install");
    for my $bad ("abc", "/bin/sh", "/nonexistent/perl") {
        local $ENV{CARAVAN_PERL} = $bad;
        for my $cmd (["perl", "find"], ["exec", "perl", "-e", "print qq{ran\\n}"], ["install"]) {
            $app->run(@$cmd);
            isnt $app->exit_code, 0, "CARAVAN_PERL=$bad: caravan @$cmd[0,1] fails";
            like $app->stderr, qr/CARAVAN_PERL=\Q$bad\E: /, "naming it" or diag $app->stderr;
            unlike $app->stdout, qr/^ran$/m, "and runs nothing";
        }
    }
    {
        local $ENV{CARAVAN_PERL} = "system";
        $app->run("exec", "perl", "-e", "print qq{ran\\n}");
        like $app->stdout, qr/^ran$/m, "CARAVAN_PERL=system still works" or diag $app->stderr;
    }
    $app->write_file(".perl-version", "abc\n");
    $app->run("exec", "perl", "-e", "print qq{ran\\n}");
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
    $app->run("perl", "find", "5.98");
    like $app->stdout, qr{versions/5\.98\.0/bin/perl$}m, "caravan perl find 5.98 too" or diag $app->stderr;
    $app->run("perl", "find", "5.98.0-RC2");
    like $app->stdout, qr{versions/5\.98\.0-RC2/bin/perl$}m, "the candidate only by its name" or diag $app->stderr;
    $plenv->child("versions/$_")->remove_tree for "5.98.0", "5.98.0-RC2";
};

subtest "caravan perl list: the system perl's version, and the perls caravan won't simply pick" => sub {
    my $app = cli(clean => 1);
    fake_perl($plenv->child("versions/$_")) for "5.98.0", "5.98.0-RC2", "5.8.9";
    $app->run_ok("perl", "list");
    my $out = $app->stdout;
    like $out, qr{^  5\.98\.0 +plenv +\S+/5\.98\.0/bin/perl$}m, "a release, as it is" or diag $out;
    like $out, qr{^  5\.98\.0-RC2 +plenv +\S+  \(release candidate: used only by its full name\)$}m, "a release candidate, marked";
    like $out, qr{^  5\.8\.9 +plenv +\S+  \(too old: caravan needs 5\.12 or newer\)$}m, "a perl caravan refuses, marked";
    like $out, qr{^  system +PATH +\S+  \(5\.\d+\.\d+\)$}m, "the perl on PATH, with its version";
    # * marks the pinned perl, pinned by version, as system, or by path
    {
        local $ENV{CARAVAN_PERL} = "system";
        $app->run_ok("perl", "list");
        like $app->stdout, qr{^\* system +PATH }m, "a system pin marks the PATH perl" or diag $app->stdout;
        unlike $app->stdout, qr{^\* 5\.98\.0 }m;
        $ENV{CARAVAN_PERL} = $plenv->child("versions/5.98.0/bin/perl")->stringify;
        $app->run_ok("perl", "list");
        like $app->stdout, qr{^\* 5\.98\.0 +plenv }m, "a path pin marks that perl" or diag $app->stdout;
        $ENV{CARAVAN_PERL} = "5.98.0";
        $app->run_ok("perl", "list");
        like $app->stdout, qr{^\* 5\.98\.0 +plenv }m, "a version pin marks it" or diag $app->stdout;
        like $app->stdout, qr{^  system }m;
    }
    $plenv->child("versions/$_")->remove_tree for "5.98.0", "5.98.0-RC2", "5.8.9";
};

subtest "caravan perl find and install say what to run next" => sub {
    my $app = cli(clean => 1);
    $app->run("perl", "find");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/no perl pinned here \(no \.perl-version\): pin one with `caravan perl pin VERSION`/, "find with no pin suggests caravan perl pin" or diag $app->stderr;
    # a fresh release list: nothing is fetched
    my $list = $app->dir->child(".state/cache/perls-releases.json");
    $list->parent->mkpath;
    my @assets = map +{ name => "perl-$_.tar.gz", browser_download_url => "file:///nonexistent.tar.gz" }, qw(darwin-arm64 darwin-amd64 linux-arm64 linux-amd64);
    $list->spew(JSON::PP::encode_json([{ tag_name => "5.98.0.0", prerelease => JSON::PP::false, draft => JSON::PP::false, assets => \@assets }]));
    $app->run("perl", "install", "5.96");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/no relocatable-perl release for 5\.96 on this platform \(the nearest is 5\.98\.0\.0\): `caravan perl list --available` lists them/, "a version with no release points at the list" or diag $app->stderr;
    # caravan install's download of a perl it's given names the version too
    $app->write_cpanfile("mirror 'http://127.0.0.1:9/';\nrequires 'Try::Tiny';\n");
    $app->cmd("env", "CARAVAN_PERL=5.96", $caravan, "install");
    isnt $app->exit_code, 0, "caravan install with CARAVAN_PERL=5.96 fails";
    like $app->stderr, qr/no relocatable-perl release for 5\.96 on this platform/, "naming the version" or diag $app->stderr;
};

# requires 'perl' isn't a dist to install or count (from Carmel's t/perl_count.t)
subtest "requires 'perl', '5.10.1' with Path::Tiny: perl is no dist" => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'perl', '5.10.1';\nrequires 'Path::Tiny';\n");
    $app->run_ok("install");
    unlike $app->stderr, qr/\bperl\b.*(?:on CPAN|Can't find)|^ \+ perl\b/mi, "nothing looks perl up on CPAN or installs it" or diag $app->stderr;
    like $app->stderr, qr/^ \+ Path-Tiny [\d.]+$/m, "Path::Tiny is installed";
    my @pinned = $app->dir->child("cpanfile.snapshot")->slurp =~ /^  (\S+)$/mg;
    ok +(grep /^Path-Tiny-/, @pinned), "the snapshot pins Path::Tiny" or diag "@pinned";
    ok !(grep /^perl-/i, @pinned), "... and nothing for perl" or diag "@pinned";
    my ($count) = $app->stderr =~ /^Installed (\d+) dists? /m;
    is $count, scalar(@pinned), "the summary counts the snapshot's dists, perl not among them" or diag $app->stderr;
    $app->run_ok("list");
    like $app->stdout, qr/^Path::Tiny \([\d.]+\)$/m, "list has Path::Tiny";
    unlike $app->stdout, qr/^perl\b/mi, "... and nothing for perl";
};

# a requires 'perl' the perl in use meets (from Carton's xt/cli/perl.t): the install goes ahead
subtest "requires 'perl', '5.8.5': the perl in use meets it" => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'perl', '5.8.5';\nrequires 'Hash::MultiValue';\n");
    $app->run_ok("install");
    like $app->dir->child("cpanfile.snapshot")->slurp, qr/^  Hash-MultiValue-[\d.]+$/m, "the snapshot pins Hash::MultiValue";
    $app->run_ok("list");
    like $app->stdout, qr/^Hash::MultiValue \([\d.]+\)$/m, "list has it";
    $app->run_ok("exec", "perl", "-MHash::MultiValue", "-e", 'print "ok"');
    is $app->stdout, "ok", "exec loads it";
};

done_testing;
