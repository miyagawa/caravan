# caravan: an XS dist's install.json names the dist's main module and its provides. From
# cpanminus's xt/blib_install.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");
$app->run_ok("lib", "install", "-L", "lib", "dist:FLORA/FCGI-0.74.tar.gz");
my $data = installed($lib)->{"FCGI-0.74"};
is $data->{name}, "FCGI";
ok exists $data->{provides}{FCGI};
ok module_file($lib, "FCGI"), "FCGI.pm in the lib";

done_testing;
