# bead: `bead add` with a local archive, a git repo, and Module=SOURCE (PER-82)
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();
plan skip_all => "no git" unless `git --version` =~ /git/;

my $bead = Bead::XT::bead_bin();
my $app = cli();
my $dir = $app->dir;

sub dist_files {
    my ($root, $name, $module, $version) = @_;
    (my $path = "lib/$module.pm") =~ s{::}{/}g;
    $root->child($path)->parent->mkpath;
    $root->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$module", VERSION_FROM => "$path");\n});
    $root->child($path)->spew(qq{package $module;\nour \$VERSION = "$version";\n1;\n});
    $root->child('META.json')->spew(qq({"name":"$name","version":"$version","meta-spec":{"version":2},"provides":{"$module":{"file":"$path","version":"$version"}}}\n));
}

# a local archive: the module comes from its META
my $build = $dir->child('build/Bead-XT-Src-1');
dist_files($build, 'Bead-XT-Src', 'Bead::XT::Src', '1');
$dir->child('vendor')->mkpath;
system("tar", "-C", $dir->child('build'), "-czf", $dir->child('vendor/Bead-XT-Src-1.tar.gz'), "Bead-XT-Src-1") == 0 or die;

$app->write_cpanfile("# deps\n");
$app->cmd_ok($bead, "add", "./vendor/Bead-XT-Src-1.tar.gz");
is $dir->child('cpanfile')->slurp, "# deps\nrequires 'Bead::XT::Src', url => 'file:vendor/Bead-XT-Src-1.tar.gz';\n", "url relative to the cpanfile";
$app->cmd_ok($bead, "exec", "perl", "-MBead::XT::Src", "-e", 'print $Bead::XT::Src::VERSION');
is $app->stdout, "1";

# a git repo whose name isn't its module's: the guess fails, the cpanfile is restored
my $repo = $dir->child('Gt-Dist.git');
dist_files($repo, 'Bead-XT-Gt', 'Bead::XT::Gt', '1');
my @git = ("git", "-C", "$repo", "-c", "user.name=t", "-c", "user.email=t\@t");
system(@git, "init", "-q") == 0 or die;
system(@git, "add", "-A") == 0 && system(@git, "commit", "-qm", "one") == 0 && system(@git, "tag", "v1") == 0 or die;
dist_files($repo, 'Bead-XT-Gt', 'Bead::XT::Gt', '2');
system(@git, "commit", "-qam", "two") == 0 or die;

my $before = $dir->child('cpanfile')->slurp;
$app->cmd($bead, "add", "file://$repo\@v1");
isnt $app->exit_code, 0, "a wrong guess fails";
like $app->stderr, qr/Gt::Dist was guessed from \S+'s name; .* bead add Its::Module=/, "and says how to name it";
is $dir->child('cpanfile')->slurp, $before, "the cpanfile is restored";

# named, with --ref
$app->cmd_ok($bead, "add", "--ref", "v1", "Bead::XT::Gt=file://$repo");
like $dir->child('cpanfile')->slurp, qr/^requires 'Bead::XT::Gt', git => 'file:\/\/\Q$repo\E', ref => 'v1';$/m;
$app->cmd_ok($bead, "exec", "perl", "-MBead::XT::Gt", "-e", 'print $Bead::XT::Gt::VERSION');
is $app->stdout, "1", "the ref's version";

# adding it again replaces the line
chomp(my $head = `git -C $repo rev-parse HEAD`);
$app->cmd_ok($bead, "add", "Bead::XT::Gt=file://$repo\@$head");
my $cf = $dir->child('cpanfile')->slurp;
is(() = $cf =~ /Bead::XT::Gt/g, 1, "one line for the module");
like $cf, qr/ref => '$head'/;
$app->cmd_ok($bead, "exec", "perl", "-MBead::XT::Gt", "-e", 'print $Bead::XT::Gt::VERSION');
is $app->stdout, "2", "the new ref's build, not the stored v1 (PER-90)";

# a source edited by hand works the same, and back again: v1's build is from tag v1
my $text = $dir->child('cpanfile')->slurp;
$text =~ s/ref => '$head'/ref => 'v1'/;
$dir->child('cpanfile')->spew($text);
$app->cmd_ok($bead, "install");
$app->cmd_ok($bead, "exec", "perl", "-MBead::XT::Gt", "-e", 'print $Bead::XT::Gt::VERSION');
is $app->stdout, "1", "the ref in the cpanfile decides";

$app->cmd($bead, "add", "./vendor/Nope-1.tar.gz");
isnt $app->exit_code, 0;
like $app->stderr, qr/no such file/;

done_testing;
