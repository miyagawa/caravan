# bead: `bead perl find` never downloads.
# Nothing here reaches GitHub: a proxy that isn't there stops any request.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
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
