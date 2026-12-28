# caravan: --default-index replaces CPAN with the mirror given, for the index and the
# archives. From cpanminus's xt/mirror.t: its --from and -M blocks (the mirror given
# replaces --mirror's); the --mirror-only --info block is in lib_install_dry_run.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli(own_home => 1);
my $lib = $app->dir->child("lib");
$app->run("lib", "install", "-L", "lib", "--default-index", "https://cpan.metacpan.org", "Try::Tiny");
is $app->exit_code, 0 or diag $app->stderr;
my $v = installed_version($lib, "Try-Tiny");
ok $v, "installed";
like installed($lib)->{"Try-Tiny-$v"}{pathname}, qr{^E/ET/ETHER/Try-Tiny-}, "the index's release";
my $log = $app->build_log;
like $log, qr{^Mirrors: https://cpan\.metacpan\.org\b}m, "the mirror first" or diag $log;
like $log, qr{^Fetching https://cpan\.metacpan\.org/authors/id/E/ET/ETHER/Try-Tiny-\Q$v\E\.tar\.gz$}m, "the archive from it";

done_testing;
