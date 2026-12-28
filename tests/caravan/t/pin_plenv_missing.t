# caravan: in a project whose .perl-version names a perl caravan installed but plenv doesn't
# have, plenv's `perl` shim fails; caravan install (caravan carton install too) runs on caravan's
# perl instead of failing to read the shim's configuration.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Config;


my $app = cli(clean => 1);
my $state = $app->dir->child(".state");
# caravan's "5.99": the perl running the tests, behind a wrapper so the artifact repository sees its own path
my $managed = $state->child("caravan-home/perls/5.99.0.1/bin");
$managed->mkpath;
$managed->child("perl")->spew("#!/bin/sh\nexec $^X \"\$@\"\n");
chmod 0755, $managed->child("perl");
# a plenv root without 5.99, whose shim fails as plenv's does
my $plenv = Path::Tiny->tempdir;
$plenv->child("versions")->mkpath;
$plenv->child("shims")->mkpath;
$plenv->child("shims/perl")->spew("#!/bin/sh\necho \"plenv: version \\`5.99' is not installed\" >&2\nexit 1\n");
chmod 0755, $plenv->child("shims/perl");

$app->write_file(".perl-version", "5.99\n");
local $ENV{PLENV_ROOT} = "$plenv";
local $ENV{PATH} = "$plenv/shims:$ENV{PATH}";
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->run("carton", "install");
is $app->exit_code, 0, "caravan carton install runs on caravan's pinned perl" or diag $app->stderr;
unlike $app->stderr, qr/failed to report its configuration/;
ok $app->dir->child("local/lib/perl5/Try/Tiny.pm")->exists;

done_testing;
