# caravan: a Module::Build dist that doesn't declare Module::Build as a configure requirement
# installs where Module::Build isn't core or installed. From cpanminus's xt/mb_no_configure.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;
use Module::CoreList;

plan skip_all => "Module::Build is in core on $]"
  if $Module::CoreList::version{$]}{"Module::Build"};

my $app = cli();
my $lib = $app->dir->child("lib");

# a fresh -L lib counts only core as installed: no Module::Build
$app->run("lib", "install", "-L", "lib", 'Algorithm::C3@0.08');
is $app->exit_code, 0 or diag $app->stderr;
is installed_version($lib, "Algorithm-C3"), "0.08";
ok module_file($lib, "Algorithm::C3");

done_testing;
