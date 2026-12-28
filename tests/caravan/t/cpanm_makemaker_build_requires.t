# caravan: an installed developer release of ExtUtils::MakeMaker (7.05_19) satisfies a dist's
# MakeMaker requirement (Class-Inspector-1.27, made with Module::Install 1.04). From
# cpanminus's xt/makemaker_build_requires.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

# builds of its own: Class-Inspector is configured with this lib's MakeMaker
my $app = cli(own_home => 1);
my $lib = $app->dir->child("lib");

# install dev release of MakeMaker
$app->run_ok("lib", "install", "-L", "lib", "ExtUtils::MakeMaker\@7.05_19");
is installed_version($lib, "ExtUtils-MakeMaker"), "7.05_19";

# then install a module with Module::Install 1.04
$app->run_ok("lib", "install", "-L", "lib", "-v", "dist:ADAMK/Class-Inspector-1.27.tar.gz");
unlike $app->stderr, qr/ExtUtils::MakeMaker|ExtUtils-MakeMaker/, "the installed MakeMaker satisfies it: not built again";
like $app->build_log, qr/Checking if you have ExtUtils::MakeMaker \S+ \.\.\. Yes \(7\.05_19\)/, "Class-Inspector is configured with it";
unlike $app->build_log, qr/not in range/;
is installed_version($lib, "Class-Inspector"), "1.27", "installed Class-Inspector-1.27";
is installed_version($lib, "ExtUtils-MakeMaker"), "7.05_19", "MakeMaker stays 7.05_19";
ok module_file($lib, "Class::Inspector");

done_testing;
