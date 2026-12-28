# caravan: a dependency whose requirement no release satisfies (Facebook::Graph 1.0500 wants
# AnyEvent::HTTP::LWP::UserAgent 0.8, and 0.10 < 0.8) fails the install, with or without
# the dependency already installed. From cpanminus's xt/conflict-deps.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

# ported: the original first uninstalled both from the site lib; a fresh -L lib has neither
# own_log: the build.log is this test's (the dependencies' builds are shared: what's checked
# is how the requirement is resolved)
my $app = cli(own_log => 1);
my $lib = $app->dir->child("lib");

# ported: --skip-installed is the default
$app->run_fails("lib", "install", "-L", "lib", "Facebook::Graph\@1.0500");
like $app->stderr, qr/Found AnyEvent::HTTP::LWP::UserAgent .* which doesn't satisfy 0\.8/;
ok !installed_version($lib, "Facebook-Graph"), "Facebook::Graph isn't installed";

$app->run_ok("lib", "install", "-L", "lib", "AnyEvent::HTTP::LWP::UserAgent\@0.10");
is installed_version($lib, "AnyEvent-HTTP-LWP-UserAgent"), "0.10", "installed AnyEvent-HTTP-LWP-UserAgent-0.10";

# ported: cpanm said "Installed version (0.10) of AnyEvent::HTTP::LWP::UserAgent is not in
# range '0.8'"; caravan looks for a release that satisfies it, and finds none
$app->run_fails("lib", "install", "-L", "lib", "Facebook::Graph\@1.0500");
like $app->stderr, qr/AnyEvent::HTTP::LWP::UserAgent \S*0\.10 .*doesn't satisfy 0\.8/;
like $app->build_log, qr/Checking if you have AnyEvent::HTTP::LWP::UserAgent 0\.8 \.\.\. No \(0\.10 < 0\.8\)/, "the installed 0.10 is found and judged too old";
ok !installed_version($lib, "Facebook-Graph"), "Facebook::Graph isn't installed";
is installed_version($lib, "AnyEvent-HTTP-LWP-UserAgent"), "0.10", "AnyEvent::HTTP::LWP::UserAgent stays 0.10";

done_testing;
