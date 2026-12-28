# caravan: an http(s) archive URL (GitHub's archive of a branch) as a target. From
# cpanminus's xt/github_tar.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");
my $url = "https://github.com/miyagawa/Hash-MultiValue/archive/master.tar.gz";
$app->run_ok("lib", "install", "-L", "lib", $url);
my($dist) = grep /^Hash-MultiValue-/, keys %{ installed($lib) };
ok $dist, "installed Hash-MultiValue-" or diag explain installed($lib);
is $dist && installed($lib)->{$dist}{target}, $url, "from the URL";
ok module_file($lib, "Hash::MultiValue"), "Hash/MultiValue.pm in the lib";

done_testing;
