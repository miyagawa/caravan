# bead: a pinned perl is checked. A .perl-version, BEAD_PERL or --perl perl that the
# cpanfile's `requires 'perl'` rules out fails project commands, and `bead perl pin` won't
# pin one (nor download one to find out); a pinned perl that isn't installed fails exec and
# run instead of running another perl; `bead perl install` of an installed perl needs no
# network, and offline it uses the last release list, however old; `bead perl find` never
# downloads. Nothing here reaches GitHub: a proxy that isn't there stops any request.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use JSON::PP;
use Path::Tiny;

my $bead = Bead::Test::bead_bin();
my $plenv = Path::Tiny->tempdir;
$plenv->child("versions")->mkpath;
local $ENV{PLENV_ROOT} = "$plenv";
local $ENV{PERLBREW_ROOT} = Path::Tiny->tempdir->stringify;
delete local $ENV{BEAD_PERL};
delete local $ENV{BEAD_NO_PERL_DOWNLOAD};
local @ENV{qw(http_proxy https_proxy HTTP_PROXY HTTPS_PROXY ALL_PROXY all_proxy)} = ("http://127.0.0.1:9") x 6;
delete local @ENV{qw(NO_PROXY no_proxy)};

my $wrapper = "#!/bin/sh\nexec $^X \"\$@\"\n";

# bead's perl named TAG: the perl running the tests, behind a wrapper with its own path
sub bead_perl {
    my($app, $tag) = @_;
    my $bin = $app->dir->child(".state/bead-home/perls/$tag/bin");
    $bin->mkpath;
    $bin->child("perl")->spew($wrapper);
    chmod 0755, $bin->child("perl");
    $bin->child("perl");
}

my $ran = qr/^ran$/m;
my @exec = ("exec", "perl", "-e", "print qq{ran\\n}");

subtest "a pin that requires 'perl' rules out" => sub {
    my $app = cli(clean => 1);
    bead_perl($app, "5.99.0.1");
    $app->write_file(".perl-version", "5.99.0\n");
    $app->write_cpanfile("mirror 'http://127.0.0.1:9/';\nrequires 'perl', '5.010';\n");
    $app->cmd_ok($bead, "install");
    $app->cmd_ok($bead, @exec);
    like $app->stdout, $ran, "a pin that meets it runs";

    $app->write_cpanfile("mirror 'http://127.0.0.1:9/';\nrequires 'perl', '5.999';\n");
    $app->dir->child("cpanfile.snapshot")->remove;
    my $pinned = qr/cpanfile requires perl 5\.999, and the perl pinned in \S+\.perl-version, \d+\.\d+\.\d+ \(\S+5\.99\.0\.1\/bin\/perl\), doesn't satisfy it: pin one that does with `bead perl pin VERSION`/;
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0, "install fails";
    like $app->stderr, $pinned, "naming the requirement, the pin and its perl" or diag $app->stderr;
    ok !$app->dir->child("cpanfile.snapshot")->exists, "no snapshot is written";
    for my $cmd ([@exec], ["run", "perl", "-e", "print qq{ran\\n}"]) {
        $app->cmd($bead, @$cmd);
        isnt $app->exit_code, 0, "bead $cmd->[0] fails";
        like $app->stderr, $pinned, "saying why" or diag $app->stderr;
        unlike $app->stdout, $ran, "and runs nothing";
    }
    {
        local $ENV{BEAD_PERL} = "5.99.0";
        $app->cmd($bead, "install");
        isnt $app->exit_code, 0, "BEAD_PERL too";
        like $app->stderr, qr/and the perl BEAD_PERL names, \d+\.\d+\.\d+ \(\S+\), doesn't satisfy it: set BEAD_PERL to one that does/ or diag $app->stderr;
    }
    $app->cmd($bead, "cpm", "install", "--perl", "5.99.0");
    isnt $app->exit_code, 0, "--perl too";
    like $app->stderr, qr/and the perl --perl names, \d+\.\d+\.\d+ \(\S+\), doesn't satisfy it: pass --perl one that does/ or diag $app->stderr;

    # 5.99 is 5.990 as a decimal version
    $app->write_cpanfile("mirror 'http://127.0.0.1:9/';\nrequires 'perl', '5.99';\n");
    $app->cmd($bead, "install");
    like $app->stderr, qr/cpanfile requires perl 5\.99 \(5\.99 is 5\.990 as a decimal version; for perl 5\.99 write 5\.099 or v5\.99\.0\), and the perl pinned in /, "with the decimal-version hint" or diag $app->stderr;
};

subtest "bead perl pin checks requires 'perl'" => sub {
    my $app = cli(clean => 1);
    bead_perl($app, "5.99.0.1");
    $app->write_cpanfile("requires 'perl', '5.999';\n");
    $app->cmd($bead, "perl", "pin", "5.99.0");
    isnt $app->exit_code, 0, "an installed perl it rules out isn't pinned";
    like $app->stderr, qr/cpanfile requires perl 5\.999, and perl \d+\.\d+\.\d+ \(\S+5\.99\.0\.1\/bin\/perl\) doesn't satisfy it, so it isn't pinned/ or diag $app->stderr;
    ok !$app->dir->child(".perl-version")->exists, "nothing is pinned";

    local $ENV{BEAD_NO_PERL_DOWNLOAD} = 1;
    $app->cmd($bead, "perl", "pin", "5.98.7");
    isnt $app->exit_code, 0, "a version it rules out isn't downloaded to find out";
    like $app->stderr, qr/cpanfile requires perl 5\.999, and perl 5\.98\.7 doesn't satisfy it, so it isn't pinned/ or diag $app->stderr;
    unlike $app->stderr, qr/BEAD_NO_PERL_DOWNLOAD/, "before any download";
    ok !$app->dir->child(".perl-version")->exists;

    $app->write_cpanfile("requires 'perl', '5.010';\n");
    $app->cmd_ok($bead, "perl", "pin", "5.99.0");
    is $app->dir->child(".perl-version")->slurp, "5.99.0\n", "one it meets is pinned";
};

subtest "a pinned perl that isn't installed" => sub {
    my $app = cli(clean => 1);
    my $perl = bead_perl($app, "5.99.0.1");
    $app->write_file(".perl-version", "5.99.0\n");
    $app->write_cpanfile("mirror 'http://127.0.0.1:9/';\n");
    $app->cmd_ok($bead, "install");
    $perl->parent->parent->remove_tree;

    # a plenv shim on PATH that fails as plenv's does for a version it lacks
    my $shims = Path::Tiny->tempdir;
    $shims->child("perl")->spew("#!/bin/sh\necho \"plenv: version \\`5.99.0' is not installed\" >&2\nexit 1\n");
    chmod 0755, $shims->child("perl");
    my $missing = qr/the perl pinned in \S+\.perl-version \(5\.99\.0\) isn't installed: run `bead install` or `bead perl install 5\.99\.0`/;
    for my $path ($ENV{PATH}, "$shims:$ENV{PATH}") {
        local $ENV{PATH} = $path;
        for my $cmd ([@exec], ["run", "perl", "-e", "print qq{ran\\n}"]) {
            $app->cmd($bead, @$cmd);
            isnt $app->exit_code, 0, "bead $cmd->[0] fails";
            like $app->stderr, $missing, "saying how to install it" or diag $app->stderr;
            unlike $app->stderr, qr/plenv: version/, "not plenv's error";
            unlike $app->stdout, $ran, "and runs no other perl";
        }
    }
    {
        local $ENV{BEAD_PERL} = "5.99.0";
        $app->cmd($bead, @exec);
        like $app->stderr, qr/the perl BEAD_PERL names \(5\.99\.0\) isn't installed/, "BEAD_PERL too" or diag $app->stderr;
    }
    local $ENV{BEAD_NO_PERL_DOWNLOAD} = 1;
    $app->cmd($bead, "install");
    like $app->stderr, qr/perl 5\.99\.0 isn't installed and BEAD_NO_PERL_DOWNLOAD is set/, "install still installs it" or diag $app->stderr;
};

subtest "bead perl install offline" => sub {
    my $app = cli(clean => 1);
    bead_perl($app, "5.99.0.1");
    my $list = $app->dir->child(".state/cache/perls-releases.json");
    for my $spec ("5.99", "5.99.0", "5.99.0.1") {
        $app->cmd($bead, "perl", "install", $spec);
        is $app->exit_code, 0, "bead perl install $spec of an installed perl" or diag $app->stderr;
        like $app->stderr, qr/perl 5\.99\.0\.1 is already installed in /;
    }
    ok !$list->exists, "without the release list";

    # an old release list, and a release in it served from a file
    my $tree = Path::Tiny->tempdir;
    $tree->child("perl/bin")->mkpath;
    $tree->child("perl/bin/perl")->spew($wrapper);
    chmod 0755, $tree->child("perl/bin/perl");
    my $tarball = $app->dir->child("perl.tar.gz");
    system("tar", "czf", "$tarball", "-C", "$tree", "perl") == 0 or die "tar failed";
    my @assets = map +{ name => "perl-$_.tar.gz", browser_download_url => "file://$tarball" }, qw(darwin-arm64 darwin-amd64 linux-arm64 linux-amd64);
    $list->parent->mkpath;
    $list->spew(encode_json([{ tag_name => "5.98.0.0", prerelease => JSON::PP::false, draft => JSON::PP::false, assets => \@assets }]));
    my $old = time - 3 * 86400;
    utime $old, $old, "$list";
    $app->cmd($bead, "perl", "install", "5.98");
    is $app->exit_code, 0, "a perl that isn't installed, offline" or diag $app->stderr;
    like $app->stderr, qr/^! couldn't list the prebuilt perls \(.*\): using the list fetched 3 days ago$/m, "says it uses the old list, in one line" or diag $app->stderr;
    ok $app->dir->child(".state/bead-home/perls/5.98.0.0/bin/perl")->exists, "and installs from it";
    like $app->stderr, qr/^Downloading perl 5\.98\.0\.0 \(file:\S+\)\n(?s:.*)^Installed perl 5\.98\.0\.0 into /m, "plain progress lines" or diag $app->stderr;
    unlike $app->stderr, qr/^--->/m, "not cpanm's --->";
};

subtest "bead perl find never downloads" => sub {
    my $app = cli(clean => 1);
    my $perl = bead_perl($app, "5.99.0.1");
    $app->cmd_ok($bead, "perl", "find", "5.99");
    is $app->stdout, "$perl\n", "an installed perl";
    $app->cmd($bead, "perl", "find", "5.98.1");
    isnt $app->exit_code, 0, "a version that isn't installed fails";
    like $app->stderr, qr/perl 5\.98\.1 isn't installed: run `bead perl install 5\.98\.1`/ or diag $app->stderr;
    unlike $app->stderr, qr/installing it|Downloading/, "without a download";
    $app->write_file(".perl-version", "5.98.1\n");
    $app->cmd($bead, "perl", "find");
    isnt $app->exit_code, 0, "a pinned one too";
    like $app->stderr, qr/the perl pinned in \S+\.perl-version: perl 5\.98\.1 isn't installed: run `bead perl install 5\.98\.1`/ or diag $app->stderr;
    ok !$app->dir->child(".state/cache/perls-releases.json")->exists, "the release list isn't fetched";
    ok !$app->dir->child(".state/bead-home/perls/5.98.1.0")->exists;
};

done_testing;
