# caravan: `-i DIR` and `--default-index DIR` read a package index directory, and its
# archives. From cpanminus's xt/mirror-index.t (its --mirror-index xt/mirror.txt is the
# index cpan_index builds from the same entries).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");
my $repo = cpan_index($app, "repo",
    "Hash::MultiValue 0.02 M/MI/MIYAGAWA/Hash-MultiValue-0.02.tar.gz",
    "TimeDate undef G/GB/GBARR/TimeDate-1.20.tar.gz",
    "URI::Escape 3.31 G/GA/GAAS/URI-1.60.tar.gz");

# the index lists Hash::MultiValue 0.02: that is the release, though CPAN has newer
$app->run("lib", "install", "-L", "lib", "-i", $repo, "Hash::MultiValue");
is $app->exit_code, 0 or diag $app->stderr;
is installed_version($lib, "Hash-MultiValue"), "0.02", "the index's release";
is installed($lib)->{"Hash-MultiValue-0.02"}{pathname}, "M/MI/MIYAGAWA/Hash-MultiValue-0.02.tar.gz";

# a range the index's release satisfies, with the index alone (cpanm --mirror-only
# --cascade-search URI::Escape~3)
$app->run("lib", "install", "-L", "lib", "--default-index", $repo, "URI::Escape>=3");
is $app->exit_code, 0 or diag $app->stderr;
is installed_version($lib, "URI"), "1.60", "URI-1.60, whose URI::Escape is 3.31";
ok module_file($lib, "URI::Escape");

# a module the index lists with version undef
$app->run("lib", "install", "-L", "lib", "--default-index", $repo, "TimeDate");
is $app->exit_code, 0 or diag $app->stderr;
is installed_version($lib, "TimeDate"), "1.20";
is installed($lib)->{"TimeDate-1.20"}{pathname}, "G/GB/GBARR/TimeDate-1.20.tar.gz";

done_testing;
