# bead: an older release cpanmetadb's history places on BackPAN installs by Foo@version:
# CPAN's archive chain is tried in order, BackPAN after the mirrors. From cpanminus's
# xt/backpan_search.t (cpanminus #703); its --dev and --info blocks are in
# lib_install_dev.t and lib_install_dry_run.t.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Bead::Test::LibDir;

my $app = cli(own_home => 1);
my $lib = $app->dir->child("lib");

$app->run("lib", "install", "-L", "lib", "Net::LDAP::Server::Test\@0.14");
is $app->exit_code, 0 or diag $app->stderr;
is installed_version($lib, "Net-LDAP-Server-Test"), "0.14", "the exact release";
is installed($lib)->{"Net-LDAP-Server-Test-0.14"}{pathname}, "K/KA/KARMAN/Net-LDAP-Server-Test-0.14.tar.gz";
ok module_file($lib, "Net::LDAP::Server::Test");

# the mirror is asked first; BackPAN only after it
my @fetches = $app->build_log =~ m{^Fetching (\S+/Net-LDAP-Server-Test-0\.14\.tar\.gz)$}mg;
ok @fetches, "fetched" or diag $app->build_log;
unlike $fetches[0], qr/backpan/, "not BackPAN first: $fetches[0]";

done_testing;
