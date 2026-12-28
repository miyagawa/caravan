# caravan: a `url` with a PAUSE path on a host that isn't public CPAN may serve another archive
# under a release's name. A build of that release was used for it without fetching the URL,
# so a project asking for a private mirror's Foo-1.0 got whichever Foo-1.0 was built first.
# The URL's archive is fetched (once: the download cache keeps it) and a build is used only
# when it was made from the same bytes; another archive gets its own build.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use IO::Compress::Gzip qw(gzip $GzipError);

my $app = cli(clean => 1);
my $dir = $app->dir;
my $path = 'authors/id/L/LO/LOCAL/Caravan-Test-UrlHost-1.tar.gz';

sub mirror {
    my ($name, $says) = @_;
    my $build = $dir->child("build-$name/Caravan-Test-UrlHost-1");
    $build->child('lib/Caravan/Test')->mkpath;
    $build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::UrlHost", VERSION => "1");\n});
    $build->child('lib/Caravan/Test/UrlHost.pm')->spew(qq{package Caravan::Test::UrlHost;\nour \$VERSION = "1";\nsub from { "$says" }\n1;\n});
    my $root = $dir->child($name);
    $root->child($path)->parent->mkpath;
    system("tar", "-C", $dir->child("build-$name"), "-czf", $root->child($path), "Caravan-Test-UrlHost-1") == 0 or die;
    $root->child('modules')->mkpath;
    my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", "Caravan::Test::UrlHost", 1, "L/LO/LOCAL/Caravan-Test-UrlHost-1.tar.gz");
    gzip \$text => $root->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
    $root;
}
my $one = mirror(one => 'one');
my $other = mirror(other => 'other');
# a second host with the first's archive, byte for byte
my $same = $dir->child('same');
$same->child($path)->parent->mkpath;
$one->child($path)->copy($same->child($path));

sub from {
    my $p = shift;
    $p->run("exec", "perl", "-MCaravan::Test::UrlHost", "-e", "print Caravan::Test::UrlHost->from");
    $p->stdout;
}
sub project {
    my $p = cli(clean => 1);
    $p->dir->child('.state')->remove_tree({ safe => 0 });
    symlink $dir->child('.state'), $p->dir->child('.state') or die $!;
    $p;
}

# built from a mirror's index
$app->write_cpanfile("mirror 'file:one';\nrequires 'Caravan::Test::UrlHost';\n");
$app->run_ok('install');
is from($app), "one";

# the same archive at another host's url: the build there is
my $b = project();
$b->write_cpanfile("requires 'Caravan::Test::UrlHost', url => 'file://$same/$path';\n");
$b->run_ok('install');
unlike $b->stdout . $b->stderr, qr/built 1/, "the same archive on another host is the build there is";
is from($b), "one";

# another archive under the same PAUSE path: its own build
my $c = project();
$c->write_cpanfile("requires 'Caravan::Test::UrlHost', url => 'file://$other/$path';\n");
$c->run_ok('install');
is from($c), "other", "another host's archive of the same name is built, not taken for the release";
is from($app), "one", "and the release's build is as it was";
$c->run_ok('install');
unlike $c->stdout . $c->stderr, qr/built 1/, "which isn't built again";
is from($c), "other";

# a new project asking for each gets each
my $d = project();
$d->write_cpanfile("requires 'Caravan::Test::UrlHost', url => 'file://$same/$path';\n");
$d->run_ok('install');
is from($d), "one", "the release's build still answers its own archive";
my $e = project();
$e->write_cpanfile("requires 'Caravan::Test::UrlHost', url => 'file://$other/$path';\n");
$e->run_ok('install');
unlike $e->stdout . $e->stderr, qr/built 1/, "and the other archive's build is found again";
is from($e), "other";

done_testing;
