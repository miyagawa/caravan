# caravan: a .perl-version naming a full version that no caravan, plenv or perlbrew perl has
# uses the perl on PATH when it is that exact version (actions-setup-perl's, a Docker image's),
# without downloading one; a short version (5.42) doesn't. When relocatable-perl has no build
# of a pinned version, the error names the nearest build and how to use it or the PATH perl.
# Nothing here reaches GitHub: a proxy that isn't there stops any request.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use JSON::PP;
use Path::Tiny;

plan skip_all => "POSIX sh wrappers" if $^O eq 'MSWin32';

my $plenv = Path::Tiny->tempdir;
$plenv->child("versions")->mkpath;
local $ENV{PLENV_ROOT} = "$plenv";
local $ENV{PERLBREW_ROOT} = Path::Tiny->tempdir->stringify;
delete local $ENV{CARAVAN_PERL};
delete local $ENV{CARAVAN_NO_PERL_DOWNLOAD};
local @ENV{qw(http_proxy https_proxy HTTP_PROXY HTTPS_PROXY ALL_PROXY all_proxy)} = ("http://127.0.0.1:9") x 6;
delete local @ENV{qw(NO_PROXY no_proxy)};

# the perl on PATH: the one running the tests, behind a wrapper with its own path
my $bin = Path::Tiny->tempdir;
$bin->child("perl")->spew("#!/bin/sh\nexec $^X \"\$@\"\n");
chmod 0755, $bin->child("perl");
my $path_perl = $bin->child("perl")->realpath;
local $ENV{PATH} = "$bin:$ENV{PATH}";
my $version = sprintf "%vd", $^V;
my ($minor) = $version =~ /^(\d+\.\d+)/;

subtest "a pin of the PATH perl's exact version" => sub {
    my $app = cli(clean => 1);
    $app->write_file(".perl-version", "$version\n");
    $app->write_cpanfile("requires q{strict};\n");
    $app->run("perl", "find");
    is $app->exit_code, 0, "caravan perl find" or diag $app->stderr;
    is path($app->stdout =~ s/\s+\z//r)->realpath, $path_perl, "finds the PATH perl";
    $app->run("install");
    is $app->exit_code, 0, "caravan install runs on it" or diag $app->stderr;
    unlike $app->stderr, qr/isn't installed; installing it/, "without a download";
    $app->run("exec", "perl", "-e", 'print "$^V\n"');
    is $app->exit_code, 0, "caravan exec" or diag $app->stderr;
    is $app->stdout, "v$version\n";
};

subtest "a short pin isn't the PATH perl" => sub {
    my $app = cli(clean => 1);
    $app->write_file(".perl-version", "$minor\n");
    $app->run("perl", "find");
    isnt $app->exit_code, 0, "caravan perl find $minor fails";
    like $app->stderr, qr/perl \Q$minor\E isn't installed/ or diag $app->stderr;
};

subtest "a pin with a suffix isn't the PATH perl" => sub {
    my $app = cli(clean => 1);
    $app->write_file(".perl-version", "$version-thr\n");
    $app->run("perl", "find");
    isnt $app->exit_code, 0, "caravan perl find $version-thr fails";
};

subtest "caravan exec doesn't put the PATH perl's directory first" => sub {
    my $app = cli(clean => 1);
    $app->write_file(".perl-version", "$version\n");
    $app->write_cpanfile("requires q{strict};\n");
    $app->run("install");
    is $app->exit_code, 0 or diag $app->stderr;
    local $ENV{PATH} = "/caravan-test-first:$ENV{PATH}";
    $app->run("exec", "--", "sh", "-c", 'echo "$PATH"');
    my @path = split /:/, $app->stdout =~ s/\n\z//r;
    my ($first) = grep { $path[$_] eq "/caravan-test-first" } 0..$#path;
    my ($perl_dir) = grep { $path[$_] eq "$bin" } 0..$#path;
    ok defined $first && defined $perl_dir && $first < $perl_dir, "the shell's PATH order is kept" or diag $app->stdout;
};

subtest "no build of the pinned version" => sub {
    my $app = cli(clean => 1);
    my $list = $app->dir->child(".state/cache/perls-releases.json");
    my @assets = map +{ name => "perl-$_.tar.gz", browser_download_url => "file:///nonexistent" }, qw(darwin-arm64 darwin-amd64 linux-arm64 linux-amd64);
    $list->parent->mkpath;
    $list->spew(encode_json([map +{ tag_name => $_, prerelease => JSON::PP::false, draft => JSON::PP::false, assets => \@assets }, "5.98.1.0", "5.96.0.0"]));
    $app->write_file(".perl-version", "5.98.3\n");
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->run("install");
    isnt $app->exit_code, 0, "caravan install fails";
    like $app->stderr, qr/no relocatable-perl release for 5\.98\.3 on this platform \(the nearest is 5\.98\.1\.0\)/, "names the nearest build" or diag $app->stderr;
    like $app->stderr, qr/To fix: pin the nearest build with `caravan perl pin 5\.98\.1`, or set CARAVAN_PERL=system to use the perl on PATH \(\Q$version\E, /, "and the fixes" or diag $app->stderr;
};

done_testing;
