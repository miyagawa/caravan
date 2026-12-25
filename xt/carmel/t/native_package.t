# bead: `bead package` writes vendor/cache (like carmel package / carton bundle), and
# on another host `bead install --cached` installs the project from it, downloading
# nothing: a fresh artifact repository and download cache end up with no archives fetched from CPAN.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();

my $bead = Bead::XT::bead_bin();
my $app = cli();
$app->write_cpanfile("requires 'Hash::MultiValue';\nrequires 'Try::Tiny';\n");
$app->cmd_ok($bead, "install");
$app->cmd_ok($bead, "package");
like $app->stdout, qr/^Packaged 2 dists and their index into vendor\/cache/m;
ok -e $app->dir->child("vendor/cache/modules/02packages.details.txt.gz");
ok glob($app->dir->child("vendor/cache/authors/id/*/*/*/Try-Tiny-*.tar.gz")->stringify);

my $remote = cli(clean => 1);
for my $f (qw(cpanfile cpanfile.snapshot cpanfile.snapshot.sha256)) {
    $app->dir->child($f)->copy($remote->dir->child($f));
}
$remote->cmd($bead, "install", "--cached");
isnt $remote->exit_code, 0, "--cached without vendor/cache fails";
like $remote->stderr, qr/needs vendor\/cache/;

system("cp", "-R", $app->dir->child("vendor")->stringify, $remote->dir->stringify) == 0 or die;
$remote->cmd_ok($bead, "install", "--cached", "--frozen");
like $remote->stdout, qr/Resolved 2 dists/;
my $cache = $remote->dir->child(".state/cache");
ok !-e $cache->child("dists"), "no archive downloaded" or diag `find $cache`;
$remote->cmd_ok($bead, "exec", "perl", "-MTry::Tiny", "-MHash::MultiValue", "-e", "print 'ok'");
is $remote->stdout, "ok";

# a version vendor/cache doesn't have: say it's the cache, not CPAN, that lacks it
$remote->write_cpanfile("requires 'Hash::MultiValue';\nrequires 'Try::Tiny', '== 0.31';\n");
$remote->cmd($bead, "install", "--cached");
isnt $remote->exit_code, 0;
like $remote->stderr, qr/^error: vendor\/cache has Try::Tiny \S+, which doesn't satisfy == 0\.31/m;

done_testing;
