# caravan: --pure-perl configures each dist with PUREPERL_ONLY=1, and an XS dist with a
# pure-Perl fallback installs without compiling. From cpanminus's xt/pureperl.t (its
# --pp and --pureperl spellings are both --pure-perl; --test-only is -t).
use strict;
use Test::More;
use Config;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli(own_home => 1);
my $dir = $app->dir;
my $pp = testdist($app, "CPAN-Dummy-Test-PP");

# its Makefile.PL warns "Pure Perl build" when PUREPERL_ONLY=1 is in its arguments
$app->run("lib", "install", "-L", "plain", "-t", $pp);
is $app->exit_code, 0 or diag $app->stderr;
unlike $app->build_log, qr/Pure Perl/, "without --pure-perl: a normal configure";
like $app->build_log, qr/^Building and testing CPAN-Dummy-Test-PP-0\.01$/m, "tests ran";
ok installed_version($dir->child("plain"), "CPAN-Dummy-Test-PP"), "and it's installed";

$app->run("lib", "install", "-L", "pp", "-t", "--pure-perl", $pp);
is $app->exit_code, 0 or diag $app->stderr;
like $app->build_log, qr/Pure Perl build/, "--pure-perl: PUREPERL_ONLY=1";
ok installed_version($dir->child("pp"), "CPAN-Dummy-Test-PP"), "and it's installed";

# XS with a pure-Perl fallback
my $lib = $dir->child("induce");
$app->run("lib", "install", "-L", "induce", "--pure-perl", "Scalar::Induce");
is $app->exit_code, 0 or diag $app->stderr;
ok installed_version($lib, "Scalar-Induce"), "Scalar-Induce is installed";
ok module_file($lib, "Scalar::Induce"), "with its module";
unlike $app->build_log, qr!cc.*Scalar/Induce\.o!, "nothing compiled";
ok !(() = glob("$lib/lib/perl5/$Config{archname}/auto/Scalar/Induce/*.$Config{dlext}")), "no XS object installed";

done_testing;
