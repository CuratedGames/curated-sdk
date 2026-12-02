#!/bin/bash

# Check if a parameter was passed
if [ $# -eq 0 ]
then
    echo "No parameters were passed. Please specify the version of the new release."
    exit 1
fi

echo "Starting upload of the content of the Game's folder to its Curated depot."
pathOfThisScript=$(pwd)
cd ./Curated #Point this at the folder in which you have your app build .toml files

echo "Downloading Curated Content Builder."
mkdir -p prebuilt
builder="prebuilt/curated-content-builder.exe"
builder_download="prebuilt/curated-content-builder.exe.download"
curl -fsSL -o "$builder_download" "https://github.com/CuratedGames/curated-sdk/releases/latest/download/curated-content-builder-windows-x64.exe"
if [ $? -ne 0 ]
then
    rm -f "$builder_download"
    echo "Failed to download curated-content-builder from the latest release"
    cd $pathOfThisScript
    exit 1
fi
mv -f "$builder_download" "$builder"

./$builder upload --script simple_app_build.toml --version "$1" #You can replace "simple_app_build.toml" with the name of the file that holds your depot's configuration

# Check the return value of the script
if [ $? -eq 0 ]; then
  # Script ran successfully
  echo "Upload Script ran successfully"
else
  # Script failed
  echo "Upload Script failed"
  cd $pathOfThisScript
  exit 1
fi

cd $pathOfThisScript
echo "Build ready! Please head to the Curated admin Game Build page to mark the build clean and set Default or Beta live"
