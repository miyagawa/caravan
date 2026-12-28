# caravan: a git target that doesn't clone fails with git's reason, and no
# "Couldn't find module or a distribution" after it (cpanminus #447); nothing is installed
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $repo = $app->dir->child("no-such-repo.git");
$app->run_fails("lib", "install", "-L", "lib", "git+file://$repo");
like $app->stderr, qr/^! Failed cloning git repository file:\S+no-such-repo\.git: \S/m, "git's reason";
unlike $app->stdout . $app->stderr, qr/Couldn't find module or a distribution/, "and no lookup after it";
is_deeply installed($app->dir->child("lib")), {}, "nothing installed";

done_testing;
