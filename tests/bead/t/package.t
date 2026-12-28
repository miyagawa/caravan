# bead: `bead package` writes vendor/cache (like carmel package / carton bundle), and
# on another host `bead install --cached` installs the project from it, downloading
# nothing: a fresh artifact repository and download cache end up with no archives fetched from CPAN.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';


my $app = cli();
$app->write_cpanfile("requires 'Hash::MultiValue';\nrequires 'Try::Tiny';\n");
$app->run_ok("install");
$app->run_ok("package");
like $app->stdout, qr/^Packaged 2 dists and their index into vendor\/cache/m;
like $app->stdout, qr/^Ship vendor\/cache with the project \(commit it, or copy it at deploy time\)/m, "says to ship it, as the README does";
ok -e $app->dir->child("vendor/cache/modules/02packages.details.txt.gz");
ok glob($app->dir->child("vendor/cache/authors/id/*/*/*/Try-Tiny-*.tar.gz")->stringify);

my $remote = cli(clean => 1);
for my $f (qw(cpanfile cpanfile.snapshot cpanfile.snapshot.sha256)) {
    $app->dir->child($f)->copy($remote->dir->child($f));
}
$remote->run("install", "--cached");
isnt $remote->exit_code, 0, "--cached without vendor/cache fails";
like $remote->stderr, qr/needs vendor\/cache/;

system("cp", "-R", $app->dir->child("vendor")->stringify, $remote->dir->stringify) == 0 or die;
$remote->run_ok("install", "--cached", "--frozen");
like $remote->stderr, qr/Installed 2 dists/;
my $cache = $remote->dir->child(".state/cache");
ok !-e $cache->child("dists"), "no archive downloaded" or diag `find $cache`;
$remote->run_ok("exec", "perl", "-MTry::Tiny", "-MHash::MultiValue", "-e", "print 'ok'");
is $remote->stdout, "ok";

# a version vendor/cache doesn't have: say it's the cache, not CPAN, that lacks it
$remote->write_cpanfile("requires 'Hash::MultiValue';\nrequires 'Try::Tiny', '== 0.31';\n");
$remote->run("install", "--cached");
isnt $remote->exit_code, 0;
like $remote->stderr, qr/^error: vendor\/cache has Try::Tiny \S+, which doesn't satisfy == 0\.31/m;

# vendor/cache without an archive the snapshot pins (packaged before an update): one error,
# naming each missing release, before anything is built
my $stale = cli(clean => 1);
for my $f (qw(cpanfile cpanfile.snapshot cpanfile.snapshot.sha256)) {
    $app->dir->child($f)->copy($stale->dir->child($f));
}
system("cp", "-R", $app->dir->child("vendor")->stringify, $stale->dir->stringify) == 0 or die;
my ($tt) = glob($stale->dir->child("vendor/cache/authors/id/*/*/*/Try-Tiny-*.tar.gz")->stringify);
(my $tt_name = $tt) =~ s{.*/|\.tar\.gz$}{}g;
unlink $tt or die;
$stale->run("install", "--frozen", "--cached");
isnt $stale->exit_code, 0, "a stale vendor/cache fails";
is $stale->stderr, "error: vendor/cache has no $tt_name, which cpanfile.snapshot pins. Run `bead package` again where the project installs, to add it\n", "... once, naming the missing release";
ok !glob($stale->dir->child(".state/bead-home/builds/*/*/Hash-MultiValue-*")->stringify), "... before building anything";

# a snapshot entry the cpanfile no longer needs: its archive isn't asked for
my $obsolete = cli(clean => 1);
for my $f (qw(cpanfile.snapshot cpanfile.snapshot.sha256)) {
    $app->dir->child($f)->copy($obsolete->dir->child($f));
}
system("cp", "-R", $app->dir->child("vendor")->stringify, $obsolete->dir->stringify) == 0 or die;
$obsolete->write_cpanfile("requires 'Hash::MultiValue';\n");
unlink glob($obsolete->dir->child("vendor/cache/authors/id/*/*/*/Try-Tiny-*.tar.gz")->stringify) or die;
$obsolete->run("install", "--cached");
is $obsolete->exit_code, 0, "an entry nothing requires isn't needed from vendor/cache" or diag $obsolete->stderr;

# a build the install can't take (made with other build options) doesn't stand in for the
# archive: the check says it's missing before anything builds
my $opts = cli(clean => 1);
for my $f (qw(cpanfile cpanfile.snapshot cpanfile.snapshot.sha256)) {
    $app->dir->child($f)->copy($opts->dir->child($f));
}
system("cp", "-R", $app->dir->child("vendor")->stringify, $opts->dir->stringify) == 0 or die;
$opts->run_ok("install", "--cached");
$opts->write_cpanfile("requires 'Hash::MultiValue';\nrequires 'Try::Tiny', configure_args => 'BEAD_TEST=1';\n");
unlink glob($opts->dir->child("vendor/cache/authors/id/*/*/*/Try-Tiny-*.tar.gz")->stringify) or die;
$opts->run("install", "--cached");
isnt $opts->exit_code, 0;
is $opts->stderr, "error: vendor/cache has no $tt_name, which cpanfile.snapshot pins. Run `bead package` again where the project installs, to add it\n", "a build with other options isn't the snapshot's" or diag $opts->stderr;

# a pinned release (from Carton's xt/cli/bundle.t): vendor/cache has that archive at its
# PAUSE path, and the index lists it there
my $pinned = cli();
$pinned->write_cpanfile("requires 'Try::Tiny', '== 0.12';\n");
$pinned->run_ok("install");
$pinned->run_ok("package");
ok -f $pinned->dir->child("vendor/cache/authors/id/D/DO/DOY/Try-Tiny-0.12.tar.gz"), "vendor/cache has Try-Tiny-0.12 at its PAUSE path";
my $index = `gzip -dc @{[ $pinned->dir ]}/vendor/cache/modules/02packages.details.txt.gz`;
like $index, qr/^Written-By:\s+\S+ v\d/m, "the index names its writer, as Carton::Index does";
TODO: {
    local $TODO = "bead package writes Written-By: Carmel v<bead's version>";
    like $index, qr/^Written-By:\s+bead v/m, "... which is bead";
}
like $index, qr{^Try::Tiny\s+0\.12\s+D/DO/DOY/Try-Tiny-0\.12\.tar\.gz$}m, "and lists Try::Tiny 0.12 there";

done_testing;
