# caravan: caravan lib install -L makes no man pages, for ExtUtils::MakeMaker and Module::Build
# dists alike. From cpanminus's xt/manpages.t, the default half (the main CLI has no
# --man-pages).
use strict;
use Test::More;
use Config;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

plan skip_all => "man pages are disabled" unless $Config{installsiteman1dir} && $Config{installsiteman3dir};

# own_home: the build.log shows which build tool each dist used
my $app = cli(own_home => 1);
my $lib = $app->dir->child("lib");

$app->run_ok("lib", "install", "-L", "lib", "Hash::MultiValue"); # ExtUtils::MakeMaker
like $app->build_log, qr/Configuring Hash-MultiValue-\S+\nRunning Makefile\.PL/, "Hash::MultiValue builds with ExtUtils::MakeMaker";
$app->run_ok("lib", "install", "-L", "lib", "Tie::IxHash");      # Module::Build
like $app->build_log, qr/Configuring Tie-IxHash-\S+\nRunning Build\.PL/, "Tie::IxHash builds with Module::Build";
ok module_file($lib, "Hash::MultiValue"), "Hash::MultiValue is installed";
ok module_file($lib, "Tie::IxHash"), "Tie::IxHash is installed";

ok !-e "$lib/man", "no man pages with -L";
ok !glob("$lib/man/man3/Hash::MultiValue.*");
ok !glob("$lib/man/man3/Tie::IxHash.*");

done_testing;
