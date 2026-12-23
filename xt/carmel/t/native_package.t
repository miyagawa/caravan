# copper: `copper package` writes vendor/cache (like carmel package / carton bundle), and
# on another host `copper install --cached` installs the project from it, downloading
# nothing: a fresh store and download cache end up with no archives fetched from CPAN.
use strict;
use Test::More;
use Copper::XT;
use Copper::XT::CLI 'carmel';

plan skip_all => "copper only" unless Copper::XT::is_copper();

my $copper = Copper::XT::copper_bin();
my $app = cli();
$app->write_cpanfile("requires 'Hash::MultiValue';\nrequires 'Try::Tiny';\n");
$app->cmd_ok($copper, "install");
$app->cmd_ok($copper, "package");
like $app->stdout, qr/^Packaged 2 dists and their index into vendor\/cache/m;
ok -e $app->dir->child("vendor/cache/modules/02packages.details.txt.gz");
ok glob($app->dir->child("vendor/cache/authors/id/*/*/*/Try-Tiny-*.tar.gz")->stringify);

my $remote = cli(clean => 1);
$remote->cmd($copper, "install", "--cached");
isnt $remote->exit_code, 0, "--cached without vendor/cache fails";
like $remote->stderr, qr/needs vendor\/cache/;

for my $f (qw(cpanfile cpanfile.snapshot cpanfile.snapshot.sha256)) {
    $app->dir->child($f)->copy($remote->dir->child($f));
}
system("cp", "-R", $app->dir->child("vendor")->stringify, $remote->dir->stringify) == 0 or die;
$remote->cmd_ok($copper, "install", "--cached", "--frozen");
like $remote->stdout, qr/Resolved 2 dists/;
my $cache = $remote->dir->child(".state/cache");
ok !-e $cache->child("dists"), "no archive downloaded" or diag `find $cache`;
$remote->cmd_ok($copper, "exec", "perl", "-MTry::Tiny", "-MHash::MultiValue", "-e", "print 'ok'");
is $remote->stdout, "ok";

done_testing;
