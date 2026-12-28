# caravan: `caravan lib install dist:AUTHOR/FILE` with no index configured fetches the release
# from CPAN's archive chain (www.cpan.org, cpan.metacpan.org, BackPAN), as a module's
# release is: one purged from CPAN still installs.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

# a cold cache: the archive is fetched
my $app = cli(clean => 1);
my $lib = $app->dir->child("lib");

# Try-Tiny-0.12 is on BackPAN only
$app->run("lib", "install", "-L", "lib", "dist:DOY/Try-Tiny-0.12.tar.gz");
is $app->exit_code, 0, "a purged release by its PAUSE path" or diag $app->stderr;
is installed_version($lib, "Try-Tiny"), "0.12", "... is installed";
is installed($lib)->{"Try-Tiny-0.12"}{pathname}, "D/DO/DOY/Try-Tiny-0.12.tar.gz", "... from that path";

done_testing;
