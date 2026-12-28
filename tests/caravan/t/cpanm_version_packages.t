# caravan: a package of an installed dist (XML::SAX::ParserFactory, in XML-SAX) is up to date
# when that dist is, and --reinstall rebuilds the dist. From cpanminus's
# xt/version_packages.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");
my $inode = sub { my $f = module_file($lib, "XML::SAX::ParserFactory"); $f && held_inode($f) };

$app->run_ok("lib", "install", "-L", "lib", "XML::SAX");
my($dist) = grep /^XML-SAX-\d/, keys %{ installed($lib) };
ok $dist, "installed XML-SAX";
ok module_file($lib, "XML::SAX::ParserFactory");

# ported: cpanm's harness added --reinstall to every run, so cpanm reinstalled it
my $before = $inode->();
$app->run_ok("lib", "install", "-L", "lib", "XML::SAX::ParserFactory");
like $app->stderr, qr/XML::SAX::ParserFactory is up to date/;
is $inode->(), $before, "not installed again";

$app->run_ok("lib", "install", "-L", "lib", "--reinstall", "XML::SAX::ParserFactory");
ok installed($lib)->{$dist}, "reinstalled $dist";
ok module_file($lib, "XML::SAX::ParserFactory"), "XML/SAX/ParserFactory.pm is there after the reinstall";
isnt $inode->(), $before, "its files installed again";

done_testing;
