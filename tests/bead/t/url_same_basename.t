# bead: a build from a URL, a file or a directory has its own place in the artifact
# repository, named by where it's from. Two URLs whose archives have the same file name and
# the same dist name and version (GitHub's One/archive/v1.0.tar.gz and
# Two/archive/v1.0.tar.gz) were one artifact: the second project got the first's build, or
# replaced it under the first project (PER-150).
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $src = cli();
my $root = $src->dir;

# two repositories' v1.0 archives: each unpacks to app-1.0/ and says it's App-Thing 1.0
sub archive {
    my ($repo, $module, $name) = @_;
    $name ||= "App-Thing";
    my $d = $root->child("build/$repo/app-1.0");
    (my $path = "lib/$module.pm") =~ s{::}{/}g;
    $d->child($path)->parent->mkpath;
    $d->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$module", VERSION => "1.0", DISTNAME => "$name");\n});
    $d->child($path)->spew(qq{package $module;\nour \$VERSION = "1.0";\nsub from { "$repo" }\n1;\n});
    $d->child('META.json')->spew(qq({"name":"$name","version":"1.0","meta-spec":{"version":2},"provides":{"$module":{"file":"$path","version":"1.0"}}}\n));
    my $out = $root->child("gh/$repo/archive");
    $out->mkpath;
    system("tar", "-C", $root->child("build/$repo"), "-czf", $out->child("v1.0.tar.gz"), "app-1.0") == 0 or die;
    "file://" . $out->child("v1.0.tar.gz");
}
my $one = archive('One', 'Bead::Test::UrlOne');
my $two = archive('Two', 'Bead::Test::UrlTwo');

my $a = cli();
$a->write_cpanfile("requires 'Bead::Test::UrlOne', url => '$one';\n");
$a->cmd_ok($bead, "install");
my $b = cli();
$b->write_cpanfile("requires 'Bead::Test::UrlTwo', url => '$two';\n");
$b->cmd_ok($bead, "install");

$b->cmd($bead, "exec", "perl", "-MBead::Test::UrlTwo", "-e", "print Bead::Test::UrlTwo->from");
is $b->stdout, "Two", "the second project has its own URL's build" or diag $b->stderr;
$a->cmd($bead, "exec", "perl", "-MBead::Test::UrlOne", "-e", "print Bead::Test::UrlOne->from");
is $a->stdout, "One", "and the first project still has its own" or diag $a->stderr;
$a->cmd_ok($bead, "install");
unlike $a->stdout . $a->stderr, qr/built 1/, "which it doesn't build again";

# both in one project: one run fetches and unpacks two v1.0.tar.gz. Two dists, by their
# META: an archive named for its tag isn't named for what's in it
my $three = archive('Three', 'Bead::Test::UrlThree', 'App-Other');
my $c = cli(clean => 1);
$c->write_cpanfile("requires 'Bead::Test::UrlOne', url => '$one';\nrequires 'Bead::Test::UrlThree', url => '$three';\n");
$c->cmd_ok($bead, "install");
$c->cmd($bead, "exec", "perl", "-MBead::Test::UrlOne", "-MBead::Test::UrlThree", "-e", "print Bead::Test::UrlOne->from, Bead::Test::UrlThree->from");
is $c->stdout, "OneThree", "two URLs with one file name in one install" or diag $c->stderr;
like $c->dir->child('cpanfile.snapshot')->slurp, qr/^  App-Other-1\.0$/m, "named by their META";

done_testing;
