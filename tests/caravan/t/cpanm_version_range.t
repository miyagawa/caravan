# caravan: a dist's version-range requirements: ExtUtils::MakeMaker '> 5, < 100' is satisfied
# by core's, Hash::MultiValue '> 2' by no release, which fails the install. From
# cpanminus's xt/version_range.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

# a build of its own, for its build log
my $app = cli(own_home => 1);
my $lib = $app->dir->child("lib");
$app->run_fails("lib", "install", "-L", "lib", "-v", testdist($app, "Foo-Ver"));
# ported: "Checking ... ExtUtils::MakeMaker ... < 100 ... Yes" becomes: core's MakeMaker
# satisfies the range, so only Hash::MultiValue is a dependency to install
like $app->stderr, qr/^==> Found dependencies: Hash::MultiValue$/m, "MakeMaker '> 5, < 100' is satisfied";
ok !installed_version($lib, "ExtUtils-MakeMaker"), "and isn't installed";
like $app->build_log, qr/Checking .* ExtUtils::MakeMaker .* < 100 .* Yes/;
like $app->stderr, qr/Found Hash::MultiValue .* doesn't satisfy > 2/;
ok !installed_version($lib, "Hash-MultiValue"), "no Hash-MultiValue installed";
ok !installed_version($lib, "Foo"), "Foo isn't installed";

done_testing;
