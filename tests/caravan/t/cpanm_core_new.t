# caravan: -L with a perl whose core doesn't have CPAN::Meta yet (5.14 added it) installs it,
# though newer perls' core has it. From cpanminus's xt/core_new.t, which runs only on perls
# older than 5.14; caravan runs on 5.12 and newer, so this needs a 5.12 or 5.13 under plenv.
# Its --skip-satisfied is dropped (declined; caravan lib install leaves a satisfied module
# alone by default).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $root = $ENV{PLENV_ROOT} || "$ENV{HOME}/.plenv";
my($perl) = sort { $b cmp $a } grep -x, glob "$root/versions/5.1{2,3}.*/bin/perl";
plan skip_all => "needs a perl 5.12 or 5.13 under plenv" unless $perl;

my $app = cli();
my $lib = $app->dir->child("lib");
$app->run("lib", "install", "--perl", $perl, "-L", "lib", "CPAN::Meta");
is $app->exit_code, 0 or diag $app->stderr;
ok installed_version($lib, "CPAN-Meta"), "CPAN::Meta is installed";
ok module_file($lib, "CPAN::Meta");

done_testing;
