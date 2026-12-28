# caravan: a dist with both Build.PL and Makefile.PL is configured with Build.PL, except
# Module::Build's own dependencies, which use Makefile.PL. From cpanminus's xt/mb_eumm.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli(own_home => 1);
my $lib = $app->dir->child("lib");

# the build directory of the DIST (Name-Version) installed into the lib
sub build_dir {
    my $dist = shift;
    my $j = installed($lib)->{$dist} or return;
    my ($author) = $j->{pathname} =~ m{^\w/\w\w/([^/]+)/} or return;
    my ($dir) = glob $app->dir->child(".caravan-home/builds/*/$author/$dist");
    $dir && Path::Tiny->new($dir);
}

# which script configured a dist: Build.PL leaves ./Build, Makefile.PL a Makefile
sub configured_with {
    my $name = shift;
    my $version = installed_version($lib, $name) or return "not installed";
    my $dir = build_dir("$name-$version") or return "no build dir";
    -e $dir->child("Build") && !-e $dir->child("Makefile") ? "Build.PL"
      : -e $dir->child("Makefile") && !-e $dir->child("Build") ? "Makefile.PL"
      : "both or neither";
}

for (
    [ "ExtUtils::Install", "ExtUtils-Install", "Makefile.PL", "ExtUtils::Install is M::B dep, should use Makefile.PL" ],
    [ "Params::Validate", "Params-Validate", "Build.PL", "Build.PL only" ],
    [ "dist:BTROTT/URI-Fetch-0.08.tar.gz", "URI-Fetch", "Build.PL", "Build.PL and Makefile.PL" ],
    [ "CGI", "CGI", "Makefile.PL", "Makefile.PL only" ],
    [ "Module::Build", "Module-Build", "Build.PL", "Module::Build should build itself" ],
) {
    my ($target, $dist, $script, $name) = @$_;
    # ExtUtils::Install is core: --reinstall builds it into the lib anyway
    $app->run("lib", "install", "-L", "lib", "--reinstall", $target);
    is $app->exit_code, 0, $target or diag $app->stderr;
    is configured_with($dist), $script, $name;
    like $app->build_log, qr/^Running \Q$script\E$/m, "the build log says so";
}

done_testing;
