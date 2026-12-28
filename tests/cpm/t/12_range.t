use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);
use Test::More;
use Capture::Tiny qw(capture);
use File::pushd ();
use Path::Tiny;
use Caravan::Test;

# caravan cpm install --cpanfile FILE, with no modules: caravan install --local --cpanfile FILE,
# in the project's directory
my sub install ($req) {
    my $dir = Path::Tiny->tempdir;
    $dir->child("deps.cpanfile")->spew(qq(requires "Distribution::Metadata", "$req";\n));
    my $pushd = File::pushd::pushd($dir);
    local $ENV{PERL5LIB} = Caravan::Test::clean_perl5lib();
    local $ENV{CARAVAN_HOME} = "$dir/.caravan-home";
    local $ENV{CARAVAN_CACHE_DIR} = $ENV{CARAVAN_CACHE_DIR} || Caravan::Test::state_dir("cache");
    my($out, $err, $exit) = capture { system Caravan::Test::tool_cmd('cpm'), "install", "--cpanfile", "deps.cpanfile" };
    my($version) = map { /^\s+Distribution-Metadata-(\S+)$/m ? $1 : () } ($dir->child("deps.cpanfile.snapshot")->exists ? $dir->child("deps.cpanfile.snapshot")->slurp : '');
    ($exit, $err, $version, $dir);
}

subtest ok => sub () {
    my($exit, $err, $version, $dir) = install(">= 0.01, < 0.10");
    is $exit, 0 or diag $err;
    ok $version && $version >= 0.01 && $version < 0.10, "a version in the range is pinned ($version)";
    ok $dir->child("local/lib/perl5/Distribution/Metadata.pm")->exists, "into local/";
};

subtest ng => sub () {
    my($exit, $err, $version, $dir) = install("== 0.04");
    is $exit, 0 or diag $err;
    is $version, "0.04";
    ok $dir->child("local/lib/perl5/Distribution/Metadata.pm")->exists, "into local/";
};

done_testing;
