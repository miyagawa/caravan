# caravan: a directory dist with no META.yml is configured and writes MYMETA.yml, which its
# requirements are read from. From cpanminus's xt/mymeta.t.
use strict;
use Caravan::Test;
BEGIN { Caravan::Test::site_perl_required("configures a Module::Install dist that ships no inc/") }
use Test::More;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli(own_home => 1);
my $lib = $app->dir->child("lib");
my $foo = testdist($app, "Foo");
$app->dir->child("Foo/META.yml")->remove; # make sure

$app->run("lib", "install", "-L", "lib", $foo);
is $app->exit_code, 0 or diag $app->stderr;
ok -e $app->dir->child("Foo/MYMETA.yml"), "MYMETA.yml written";
unlike $app->build_log, qr/Could not create MYMETA\.yml/;
is installed_version($lib, "Foo"), "0.01";
ok module_file($lib, "Foo");

done_testing;
