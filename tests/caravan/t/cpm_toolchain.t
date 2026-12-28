# caravan: caravan lib install -L DIR installs older releases of the toolchain itself
# (Module::Build, ExtUtils::MakeMaker, ExtUtils::ParseXS, ExtUtils::Install), which the
# builds of other dists use. From cpm's xt/22_toolchain.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
for (
    [ module_build => "Module::Build",       "Module-Build",       "0.4232" ],
    [ eumm         => "ExtUtils::MakeMaker", "ExtUtils-MakeMaker", "7.22" ],
    [ eupxs        => "ExtUtils::ParseXS",   "ExtUtils-ParseXS",   "3.24" ],
    [ eui          => "ExtUtils::Install",   "ExtUtils-Install",   "2.02" ],
) {
    my ($name, $module, $dist, $version) = @$_;
    subtest $name => sub {
        my $lib = $app->dir->child($name);
        $app->run("lib", "install", "-L", $name, "$module\@$version");
        is $app->exit_code, 0 or diag $app->stderr;
        is installed_version($lib, $dist), $version, "$dist $version is installed";
        ok module_file($lib, $module);
    };
}

done_testing;
