# caravan: a release's shipped cpanfile isn't what it requires: its Makefile.PL is
# (cpanminus #300). A directory's cpanfile is the project's, and is. From cpanminus's
# xt/installdeps_release_cpanfile.t; its --showdeps form is in lib_install_dry_run.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");

# a tarball: the Makefile.PL's Hash::MultiValue, not the cpanfile's
# Acme::FromCpanfileOnly (which CPAN doesn't have)
$app->run("lib", "install", "-L", "lib", testdist_tarball($app, "Ships-Cpanfile-0.01"));
is $app->exit_code, 0, "the cpanfile's requirement isn't asked for" or diag $app->stderr;
is installed_version($lib, "Ships-Cpanfile"), "0.01";
ok installed_version($lib, "Hash-MultiValue"), "its Makefile.PL's requirement is installed";
unlike $app->stderr, qr/Acme::FromCpanfileOnly/;

# a directory with a cpanfile is a project: caravan install reads the cpanfile
my $d = testdist($app, "Ships-Cpanfile-0.01");
$app->run_in_dir($d, "install");
isnt $app->exit_code, 0, "the cpanfile's requirement is asked for";
like $app->stderr, qr/Acme::FromCpanfileOnly isn't on CPAN/;

done_testing;
