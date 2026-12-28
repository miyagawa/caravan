# bead: -L with a perl whose core has CGI: an upgraded CGI in the site library doesn't
# count, so CGI is installed into DIR; once DIR has the newest one, it's left alone.
# From cpanminus's xt/core_contained.t, which runs only on perls older than 5.14 (CGI in
# core); bead runs on 5.12 and newer, so this needs a 5.12 or 5.13 under plenv.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Bead::Test::LibDir;

my $root = $ENV{PLENV_ROOT} || "$ENV{HOME}/.plenv";
my($perl) = sort { $b cmp $a } grep -x, glob "$root/versions/5.1{2,3}.*/bin/perl";
plan skip_all => "needs a perl 5.12 or 5.13 under plenv" unless $perl;

my $app = cli();
my $site = $app->dir->child("site");
my $lib = $app->dir->child("lib");

{
    # this upgrades CGI in the site library
    local $ENV{BEAD_TEST_SITE_DIR} = "$site";
    $app->run("lib", "install", "--perl", $perl, "CGI");
    is $app->exit_code, 0 or diag $app->stderr;
    ok installed_version($site, "CGI"), "CGI is upgraded in the site library";
}

$app->run("lib", "install", "--perl", $perl, "-L", "lib", "CGI");
is $app->exit_code, 0 or diag $app->stderr;
ok installed_version($lib, "CGI"), "an upgraded core module is upgraded in -L's DIR too";
ok module_file($lib, "CGI");
my $record = (glob "$lib/lib/perl5/*/.meta/CGI-*/install.json")[0];
my $mtime = (stat $record)[9];

sleep 1;
$app->run("lib", "install", "--perl", $perl, "-L", "lib", "CGI");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stderr, qr/^CGI is up to date\. \(\Q@{[installed_version($lib, "CGI")]}\E\)$/m, "this time DIR has it: it's left alone";
is +(stat $record)[9], $mtime, "and not installed again";

done_testing;
