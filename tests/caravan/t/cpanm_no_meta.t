# caravan: dists with no META.yml, or a META.yml that is JSON, install. From cpanminus's
# xt/no_meta.t, which installed the latest AnyEvent::IRC and Class::Base: their releases
# have a YAML META.yml now, so these are the ones that didn't.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");

for (
    [ "dist:KENSHAN/IO-Tee-0.64.tar.gz", "IO-Tee", "0.64", "IO::Tee", "no META.yml" ],
    [ "dist:ELMEX/AnyEvent-IRC-0.96.tar.gz", "AnyEvent-IRC", "0.96", "AnyEvent::IRC", "META.yml being JSON" ],
    [ "dist:ABW/Class-Base-0.03.tar.gz", "Class-Base", "0.03", "Class::Base", "no META.yml" ],
) {
    my ($target, $dist, $version, $module, $name) = @$_;
    $app->run("lib", "install", "-L", "lib", $target);
    is $app->exit_code, 0, "$target: $name" or diag $app->stderr;
    is installed_version($lib, $dist), $version;
    ok module_file($lib, $module);
}

done_testing;
