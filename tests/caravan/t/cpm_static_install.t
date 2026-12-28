# caravan: a dist that opts in to x_static_install is built without its Makefile.PL or
# Build.PL; CARAVAN_DISABLE=static (cpm's --no-static-install) runs them. From cpm's
# xt/25_static_install.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $module = "CPAN::Test::Dummy::Perl5::StaticInstall";
my $dist = "CPAN-Test-Dummy-Perl5-StaticInstall";
my $version;

{
    my $app = cli(own_home => 1);
    my $lib = $app->dir->child("lib");
    $app->run("lib", "install", "-L", "lib", $module);
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->build_log, qr/^Distribution opts in x_static_install: 1$/m, "it opts in";
    like $app->build_log, qr/^Built blib statically$/m, "a static build";
    $version = installed_version($lib, $dist);
    like $version, qr/^v?[\d.]+$/, "$dist $version is installed";
    ok module_file($lib, $module);
}

{
    # a home of its own: the build above would be reused
    my $app = cli(own_home => 1);
    my $lib = $app->dir->child("lib");
    local $ENV{CARAVAN_DISABLE} = "static";
    $app->run("lib", "install", "-L", "lib", $module);
    is $app->exit_code, 0 or diag $app->stderr;
    unlike $app->build_log, qr/Distribution opts in x_static_install: 1/, "CARAVAN_DISABLE=static: not built statically";
    like $app->build_log, qr/^Running (?:Makefile|Build)\.PL$/m, "its Makefile.PL or Build.PL runs";
    is installed_version($lib, $dist), $version, "$dist $version is installed";
    ok module_file($lib, $module);
}

done_testing;
