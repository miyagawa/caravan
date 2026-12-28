# bead: a release by Foo@version from cpanmetadb's history is fetched from CPAN's archive
# chain in order (www.cpan.org, cpan.metacpan.org, BackPAN), stopping at the first host that
# has it; one purged from CPAN comes from BackPAN. A range two releases provide the same
# version of a package in takes the newer release. From cpanminus's xt/backpan_search.t
# (cpanminus #703); its --dev and --info blocks are in lib_install_dev.t and
# lib_install_dry_run.t. The hosts and the history are a local stand-in (BEAD_TEST_WEB).
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Bead::Test::LibDir;
use Bead::Test::Web;

my $web = Bead::Test::Web->new;
# on the mirror and BackPAN, not on www.cpan.org
$web->release('Bead-Test-Chain', '1.0', hosts => ['cpan.metacpan.org', 'backpan.perl.org']);
$web->release('Bead-Test-Chain', '2.0');
# purged from CPAN: on BackPAN alone
$web->release('Bead-Test-Gone', '1.0', hosts => ['backpan.perl.org']);
$web->release('Bead-Test-Gone', '2.0');
# Bead::Test::Same::Util is 1.0 in two releases
$web->release('Bead-Test-Same', '1.0', packages => { 'Bead::Test::Same::Util' => '1.0' });
$web->release('Bead-Test-Same', '1.1', packages => { 'Bead::Test::Same::Util' => '1.0' });
$web->release('Bead-Test-Same', '2.0', packages => { 'Bead::Test::Same::Util' => '2.0' });
local $ENV{BEAD_TEST_WEB} = $web->dir;

# clean: its own home and download cache, so each archive is fetched here, and the
# build logs are this test's
my $app = cli(clean => 1);
my $lib = $app->dir->child("lib");
my $fetches = sub {
    my ($file) = @_;
    # the run's build.log: its timeline, where each step is once (a dist's own log has its too)
    [ map { m{^https://([^/]+)/} ? $1 : $_ } $app->run_dir->child("build.log")->slurp =~ m{^Fetching (\S+/\Q$file\E)$}mg ];
};

$app->run_ok("lib", "install", "-L", "lib", "Bead::Test::Chain\@1.0");
is installed_version($lib, "Bead-Test-Chain"), "1.0", "the exact release";
is installed($lib)->{"Bead-Test-Chain-1.0"}{pathname}, "B/BE/BEADTEST/Bead-Test-Chain-1.0.tar.gz";
is_deeply $fetches->("Bead-Test-Chain-1.0.tar.gz"), ["www.cpan.org", "cpan.metacpan.org"],
    "www.cpan.org first, then the mirror, which has it: BackPAN isn't asked" or diag $app->build_log;

$app->run_ok("lib", "install", "-L", "lib", "Bead::Test::Gone\@1.0");
is installed_version($lib, "Bead-Test-Gone"), "1.0", "a release only BackPAN has";
is_deeply $fetches->("Bead-Test-Gone-1.0.tar.gz"), ["www.cpan.org", "cpan.metacpan.org", "backpan.perl.org"],
    "BackPAN after both CPAN hosts" or diag $app->build_log;

$app->run_ok("lib", "install", "-L", "lib", "Bead::Test::Same::Util<=1.0");
ok installed($lib)->{"Bead-Test-Same-1.1"}, "the newer of the two releases with Bead::Test::Same::Util 1.0"
    or diag explain [ keys %{ installed($lib) } ];
is installed_version($lib, "Bead-Test-Same"), "1.1";

done_testing;
